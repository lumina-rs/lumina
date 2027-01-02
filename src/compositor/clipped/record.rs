//! Top-level clipped-quad orchestration (`Compositor::render_clipped_quads`),
//! scroll-container blitting, and transition-screen compositing.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::api::Color;
use crate::backend::pipelines::SdfFrameUniforms;
use crate::backend::textures::TextureManager;
use crate::compositor::Compositor;
use crate::compositor::clip_planning::{ClippedGroupRange, ClippedTextPlan, PhaseCuts};
use crate::compositor::compositor::{
    IDLE_SCRATCH_SCREENS, IDLE_SCROLL_CACHE_FRAMES, IDLE_SCROLL_CACHE_SCREENS,
};
use crate::compositor::content_layer::{
    ScrollStripCopy, compute_scroll_strip_copy, scroll_rtt_active_dims,
};
use crate::compositor::error::CompositorError;
use crate::compositor::render::backdrop_subpass::intersect_scissor;
use crate::compositor::request::ScreenComposite;
use crate::compositor::resources::ViewTreeTarget;
use crate::compositor::screen_snapshot::SnapshotKey;
use crate::engine::{DamageRegion, PhysicalDamage};
use crate::layout::ScrollContainerInfo;

use super::damage_plan::ClippedBackdropCache;
use super::prepare::{DecoQuadRange, PreparedClippedFrame, RttGeometry};

/// Scroll-container RTT ready to render in Phase 0b: `(key, target, physical_origin)`.
type ScrollRttTarget = (String, Arc<ViewTreeTarget>, [f32; 2]);

/// Sibling-target DMA copy + exposed-strip render plan for an overscan crossing.
struct ScrollStripPlan {
    src_target: Arc<ViewTreeTarget>,
    copy: ScrollStripCopy,
}

/// Resolved scroll-container keys, RTT targets, optional strip-copy plans, and
/// unbucketed active extents for the current clipped frame.
struct CollectedScrollTargets {
    keys: Vec<String>,
    rtt_targets: Vec<ScrollRttTarget>,
    strip_plans: HashMap<String, ScrollStripPlan>,
    active_sizes: HashMap<String, (u32, u32)>,
}

/// Screen-transition RTT target entry shared between damage planning and screen rendering.
type ScreenTarget<'a> = (
    &'a ScreenComposite,
    [f32; 2],
    (u32, u32),
    Arc<ViewTreeTarget>,
    bool,
    SnapshotKey,
);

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
        scroll_containers: &[ScrollContainerInfo],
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
        if cw <= 0.0 || ch <= 0.0 {
            return;
        }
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

        let (sdf_clip_rect, corner_radii) = match info.clip_rounded_rect {
            Some((mask_bounds, mask_radii)) => (
                Some([
                    mask_bounds[0] * scale,
                    mask_bounds[1] * scale,
                    mask_bounds[2] * scale,
                    mask_bounds[3] * scale,
                ]),
                [
                    mask_radii[0] * scale,
                    mask_radii[1] * scale,
                    mask_radii[2] * scale,
                    mask_radii[3] * scale,
                ],
            ),
            None => (None, [0.0; 4]),
        };

        let params = crate::backend::pipelines::BlitPositionedParams {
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
            corner_radii,
            sdf_clip_rect,
            clear: false,
            scissor_rect,
        };
        if let Some(queue) = self.state.stored_queue.as_ref() {
            resources.blit_pipeline.encode_positioned_pooled(
                encoder,
                queue,
                device,
                &params,
                self.gpu_timestamps.as_ref(),
                "scroll_blit",
            );
        } else {
            resources
                .blit_pipeline
                .encode_positioned(encoder, device, &params);
        }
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
        direct_scroll_keys: &HashSet<String>,
        group_ranges: &[ClippedGroupRange],
        text_plan: &ClippedTextPlan,
        scroll_decos: &HashMap<String, Vec<DecoQuadRange>>,
        phase_cuts: &PhaseCuts,
        frame_bind_group: &wgpu::BindGroup,
        scroll_containers: &[ScrollContainerInfo],
        scale: f32,
        width: u32,
        height: u32,
        frame_uniforms: &SdfFrameUniforms,
        textures: Option<&TextureManager>,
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
                    let band_text = container_text_bands.get(band);
                    let band_deco = scroll_decos
                        .get(key.as_str())
                        .and_then(|v| v.get(band))
                        .copied()
                        .unwrap_or_default();
                    let fused_band_text =
                        (band_deco.under_count == 0).then_some(band_text).flatten();
                    let consumed = self.render_clipped_quad_groups(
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
                        fused_band_text,
                        text_scissor_rect,
                        |gr| {
                            gr.scroll_container_key.as_deref() == Some(key.as_str())
                                && gr.z_band == band_marker
                        },
                    )?;
                    if band_deco.under_count > 0 {
                        self.draw_decoration_quads_to(
                            encoder,
                            scene_view,
                            (width, height),
                            frame_bind_group,
                            textures,
                            text_scissor_rect,
                            band_deco.under_start,
                            band_deco.under_count,
                            "Lumina Direct Scroll Span Background Pass",
                            "scroll_span_background",
                        )?;
                    }
                    if let Some(band_text) = band_text {
                        self.draw_clipped_text_phase_from(
                            device,
                            encoder,
                            scene_view,
                            band_text,
                            width,
                            height,
                            text_scissor_rect,
                            consumed,
                        )?;
                    }
                    if band_deco.over_count > 0 {
                        self.draw_decoration_quads_to(
                            encoder,
                            scene_view,
                            (width, height),
                            frame_bind_group,
                            textures,
                            text_scissor_rect,
                            band_deco.over_start,
                            band_deco.over_count,
                            "Lumina Direct Scroll Edit Decoration Pass",
                            "scroll_edit_decoration",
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
        textures: Option<&TextureManager>,
        rebuild_counter: u64,
        scroll_containers: &[ScrollContainerInfo],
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
        self.finish_staging(encoder);
        self.content_layer_cache.clear_frame_epochs();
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
        textures: Option<&TextureManager>,
        rebuild_counter: u64,
        scroll_containers: &[ScrollContainerInfo],
        screen_composites: &[ScreenComposite],
        quiescent: bool,
        cursor: Option<&crate::backend::cursors::CursorPosition>,
    ) -> Result<(), CompositorError> {
        let _span = tracing::trace_span!("Compositor::render_clipped_quads", groups = groups.len())
            .entered();

        let total_quads: u32 = groups.iter().map(|g| g.quads.len() as u32).sum();
        let mut tracker =
            crate::compositor::frame_capture::FrameCaptureTracker::new(self.frame_number + 1);
        tracker.add_quads(total_quads);
        tracker.set_render_target_count(1);
        tracker.add_text_regions(self.state.text.queued_len() as u32);
        self.frame_tracker = Some(tracker);

        self.frame_number += 1;

        // Begin the frame's buffers, and its registry epoch if no RTT prep
        // pass (a transformed tree) already did, then mark the frame consumed
        // so the next one prepares afresh. The two statements stay adjacent:
        // the flag must reset even if rendering below errors out.
        self.prepare_frame_resources();
        self.state.frame_resources_prepared = false;

        #[cfg(feature = "profiler")]
        let t_prep = web_time::Instant::now();
        let prepared = self.prepare_clipped_frame(
            encoder,
            groups,
            clear_color,
            time,
            textures,
            scroll_containers,
            screen_composites,
            cursor,
            quiescent,
        )?;
        #[cfg(feature = "profiler")]
        self.profiler
            .record_phase("render:prepare", t_prep.elapsed());

        let surface_format = self
            .state
            .surface_format
            .ok_or(CompositorError::NotInitialized)?;

        #[cfg(feature = "profiler")]
        let t_targets = web_time::Instant::now();
        let CollectedScrollTargets {
            keys: scroll_keys,
            rtt_targets: scroll_rtt_targets,
            strip_plans: scroll_strip_plans,
            active_sizes: scroll_active_sizes,
        } = self.collect_scroll_keys_and_targets(
            &prepared,
            scroll_containers,
            rebuild_counter,
            quiescent,
            surface_format,
        )?;
        #[cfg(feature = "profiler")]
        self.profiler
            .record_phase("render:scroll_targets", t_targets.elapsed());

        #[cfg(feature = "text")]
        {
            let cache_stats = self.state.text.text_instance_cache.frame_stats();
            tracing::debug!(
                hits = cache_stats.hits,
                misses = cache_stats.misses,
                stale = cache_stats.stale_misses,
                new = cache_stats.misses - cache_stats.stale_misses,
                entries = cache_stats.entries,
                "text cache"
            );
        }

        let screen_targets = self.resolve_screen_targets(
            &prepared.device,
            surface_format,
            &prepared.fitted_screens,
            &prepared.screen_rtt_geometry,
            &prepared.screen_snapshot_hits,
        )?;

        #[cfg(feature = "profiler")]
        let t_dmg = web_time::Instant::now();
        let damage_plan = self.plan_clipped_damage(
            prepared.wgpu_clear_color,
            &prepared.frame_uniforms,
            textures,
            &prepared.group_ranges,
            &prepared.text_plan,
            &prepared.phases.phase_cuts,
            prepared.phases.needs_stencil,
            &prepared.phase_decos,
            &prepared.scroll_decos,
            &scroll_keys,
            &prepared.fitted_scroll_infos,
            &scroll_rtt_targets,
            &prepared.direct_scroll_keys,
            &screen_targets,
            prepared.phases.num_screen_layers,
            prepared.phases.has_shared_phase,
            prepared.phases.num_overlays,
        )?;
        #[cfg(feature = "profiler")]
        self.profiler
            .record_phase("render:damage_plan", t_dmg.elapsed());

        let (draw_scene_passes, load_op, scene_scissor) = match prepared.wgpu_clear_color {
            Some(wgpu_clear) => {
                if damage_plan.scene_damage.is_empty() {
                    (false, wgpu::LoadOp::Load, None)
                } else if !damage_plan
                    .scene_damage
                    .is_full_viewport(prepared.width, prepared.height)
                {
                    if let Some(resources) = self.resources.as_ref() {
                        resources.blit_pipeline.encode_scissored_clear_pooled(
                            encoder,
                            &prepared.queue,
                            &prepared.device,
                            &prepared.scene_view,
                            wgpu_clear,
                            damage_plan.scene_damage.rect_array(),
                            prepared.width,
                            prepared.height,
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
            if dmg.is_full_viewport(prepared.width, prepared.height) {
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

        if !draw_scene_passes {
            self.pin_cached_scene_filter_layers(
                &prepared.group_ranges,
                &prepared.direct_scroll_keys,
            );
        }

        // Phase 0a: Render band-0 main tree quads into the scene texture.
        if draw_scene_passes {
            self.render_clipped_quad_groups(
                encoder,
                &prepared.scene_view,
                &prepared.group_ranges,
                load_op,
                &prepared.frame_bind_group,
                prepared.width,
                prepared.height,
                prepared.scale,
                &prepared.frame_uniforms,
                textures,
                prepared.phases.needs_stencil,
                Some(scene_backdrop_cache),
                None,
                None,
                |gr| {
                    gr.overlay_index.is_none()
                        && gr.screen_layer.is_none()
                        && !gr.shared_element
                        && gr.scroll_container_key.is_none()
                        && gr.z_band == 0
                },
            )?;
        }

        // Phase 0b: Render each fresh scroll container into its own RTT (after
        // Phase 0a so scroll-internal backdrops can sample `scene_tex`), update
        // direct-scroll cache entries, and file served-container edited text.
        #[cfg(feature = "profiler")]
        let t_fresh = web_time::Instant::now();
        self.render_fresh_scroll_containers(
            encoder,
            &prepared,
            &scroll_keys,
            &scroll_rtt_targets,
            &scroll_strip_plans,
            &scroll_active_sizes,
            &damage_plan.scroll_rtt_damage,
            textures,
            rebuild_counter,
            quiescent,
            layer_backdrop_cache,
        )?;
        #[cfg(feature = "profiler")]
        self.profiler
            .record_phase("render:fresh_scroll", t_fresh.elapsed());

        // Phase 0c: Composite scroll containers, span/edit decorations, and
        // main z-bands (0 and above) into `scene_view`.
        #[cfg(feature = "profiler")]
        let t_main = web_time::Instant::now();
        if draw_scene_passes {
            self.render_main_scene_bands(
                encoder,
                &prepared,
                &scroll_keys,
                textures,
                scene_backdrop_cache,
                scene_scissor,
                text_scissor_rect,
            )?;
        }
        #[cfg(feature = "profiler")]
        self.profiler
            .record_phase("render:main_bands", t_main.elapsed());

        // Screen-transition phases: render uncached screens to their RTTs and
        // composite all screens back to front.
        self.render_screen_layers(
            encoder,
            &prepared,
            &screen_targets,
            textures,
            draw_scene_passes,
            layer_backdrop_cache,
            scene_scissor,
        )?;

        // Shared-element morphs and overlays (tree overlays + lifted layer overlay).
        if draw_scene_passes {
            self.render_shared_and_overlay_phases(
                encoder,
                &prepared,
                textures,
                scene_backdrop_cache,
                text_scissor_rect,
            )?;
        }

        if prepared.wgpu_clear_color.is_some() {
            self.state.scene_damage.mark_persistent_scene_valid();
        }
        self.finalize_frame_tracker();

        // Finalize the composed scene to the caller's target (output colour
        // matrix when active, otherwise a verbatim opaque copy).
        self.finalize_scene_to_target(
            encoder,
            &prepared.device,
            &prepared.queue,
            &prepared.scene_view,
            target,
            prepared.width,
            prepared.height,
        )?;

        self.finish_clipped_frame(&scroll_keys);
        Ok(())
    }

    /// Collects all scroll container keys sorted outer-to-inner by unfitted
    /// area and allocates (or reuses) RTT targets for those with fresh content.
    fn collect_scroll_keys_and_targets(
        &mut self,
        prepared: &PreparedClippedFrame,
        unfitted_scroll_containers: &[ScrollContainerInfo],
        rebuild_counter: u64,
        quiescent: bool,
        surface_format: wgpu::TextureFormat,
    ) -> Result<CollectedScrollTargets, CompositorError> {
        let mut keys: HashSet<String> = prepared
            .group_ranges
            .iter()
            .filter_map(|gr| gr.scroll_container_key.as_deref().map(str::to_owned))
            .collect();
        for sc in &prepared.fitted_scroll_infos {
            keys.insert(sc.key.clone());
        }
        let mut scroll_keys: Vec<String> = keys.into_iter().collect();
        scroll_keys.sort_by_key(|key| {
            // Preserve tree pre-order (outer ancestors before nested
            // descendants) as emitted by scene generation, independent of
            // viewport area when a window shrinks below a fixed inner height.
            unfitted_scroll_containers
                .iter()
                .position(|sc| sc.key == *key)
                .unwrap_or(usize::MAX)
        });

        let mut scroll_rtt_targets: Vec<ScrollRttTarget> = Vec::new();
        let mut strip_plans: HashMap<String, ScrollStripPlan> = HashMap::new();
        let mut active_sizes: HashMap<String, (u32, u32)> = HashMap::new();
        let mut dropped_stale_targets = false;
        for key in &scroll_keys {
            if prepared.direct_scroll_keys.contains(key) {
                continue;
            }
            let has_fresh_quads = prepared
                .group_ranges
                .iter()
                .any(|gr| gr.scroll_container_key.as_deref() == Some(key.as_str()));
            let has_fresh_text = prepared.text_plan.scroll.iter().any(|(k, _)| k == key);

            if has_fresh_quads || has_fresh_text {
                let (origin, (tex_w, tex_h)) = prepared
                    .scroll_rtt_geometry
                    .get(key.as_str())
                    .copied()
                    .unwrap_or(([0.0, 0.0], (prepared.width, prepared.height)));
                let info = prepared
                    .fitted_scroll_infos
                    .iter()
                    .find(|sc| sc.key == *key);
                let active_dims = info
                    .map(|sc| {
                        let (aw, ah) = scroll_rtt_active_dims(sc, prepared.scale);
                        (aw.min(tex_w), ah.min(tex_h))
                    })
                    .unwrap_or((tex_w, tex_h));
                active_sizes.insert(key.clone(), active_dims);

                let container_epoch = self.content_layer_cache.epoch_for(key, rebuild_counter);
                let container_quiescent =
                    self.content_layer_cache.is_frame_quiescent(key, quiescent);

                let strip_plan = info.and_then(|sc| {
                    if !container_quiescent
                        || prepared.single_use_scroll.contains(key.as_str())
                        || self.content_layer_cache.is_strip_reuse_blocked(key)
                    {
                        return None;
                    }
                    let entry = self.content_layer_cache.get(key)?;
                    let old_target = entry.target.as_ref()?;
                    if !entry.quiescent
                        || entry.rendered_at_rebuild != container_epoch
                        || !entry.textures_unchanged()
                        || (entry.rendered_scale - prepared.scale).abs() > 1e-4
                        || (sc.bounds[2] - entry.rendered_bounds_size.0).abs() >= 1e-3
                        || (sc.bounds[3] - entry.rendered_bounds_size.1).abs() >= 1e-3
                    {
                        return None;
                    }
                    if self.scroll_container_has_complex_arm(prepared, key) {
                        return None;
                    }
                    let old_bounds = [
                        entry.rendered_bounds_origin.0,
                        entry.rendered_bounds_origin.1,
                        entry.rendered_bounds_size.0,
                        entry.rendered_bounds_size.1,
                    ];
                    let old_active = (
                        entry.rendered_active_size.0.min(old_target.width),
                        entry.rendered_active_size.1.min(old_target.height),
                    );
                    let copy = compute_scroll_strip_copy(
                        old_bounds,
                        entry.coverage,
                        entry.rendered_offset,
                        old_active,
                        sc.bounds,
                        sc.overscan,
                        sc.offset,
                        active_dims,
                        (tex_w, tex_h),
                        prepared.scale,
                    )?;
                    Some(ScrollStripPlan {
                        src_target: Arc::clone(old_target),
                        copy,
                    })
                });

                let target = if let Some(plan) = strip_plan {
                    // `copy_texture_to_texture` forbids aliasing src == dst, so
                    // acquire a distinct sibling target from the recycle pool.
                    let sibling = self
                        .recycled_scroll_targets
                        .iter()
                        .position(|t| {
                            t.width == tex_w
                                && t.height == tex_h
                                && !Arc::ptr_eq(t, &plan.src_target)
                        })
                        .map(|idx| self.recycled_scroll_targets.swap_remove(idx));
                    let target = match sibling {
                        Some(target) => target,
                        None => {
                            #[cfg_attr(
                                target_arch = "wasm32",
                                allow(clippy::arc_with_non_send_sync)
                            )]
                            let target = Arc::new(
                                ViewTreeTarget::new(&prepared.device, surface_format, tex_w, tex_h)
                                    .map_err(|e| CompositorError::RenderFailed(e.to_string()))?,
                            );
                            target
                        }
                    };
                    strip_plans.insert(key.clone(), plan);
                    target
                } else {
                    let target = self
                        .content_layer_cache
                        .get(key)
                        .and_then(|entry| entry.target.clone())
                        .filter(|t| t.width == tex_w && t.height == tex_h)
                        .or_else(|| {
                            let idx = self
                                .recycled_scroll_targets
                                .iter()
                                .position(|t| t.width == tex_w && t.height == tex_h)?;
                            Some(self.recycled_scroll_targets.swap_remove(idx))
                        });
                    match target {
                        Some(target) => target,
                        None => {
                            #[cfg_attr(
                                target_arch = "wasm32",
                                allow(clippy::arc_with_non_send_sync)
                            )]
                            let target = Arc::new(
                                ViewTreeTarget::new(&prepared.device, surface_format, tex_w, tex_h)
                                    .map_err(|e| CompositorError::RenderFailed(e.to_string()))?,
                            );
                            target
                        }
                    }
                };
                scroll_rtt_targets.push((key.clone(), target, origin));
            } else {
                // No fresh quads or text arrived for this container: either it
                // was skipped as a valid cache hit, or a fresh walk produced
                // empty content. Drop stale targets in the latter case so
                // Phase 0c never blits prior-epoch pixels into an empty view.
                let container_epoch = self.content_layer_cache.epoch_for(key, rebuild_counter);
                let container_quiescent =
                    self.content_layer_cache.is_frame_quiescent(key, quiescent);
                let info = prepared
                    .fitted_scroll_infos
                    .iter()
                    .find(|sc| sc.key == *key);
                let cache_still_valid = self.content_layer_cache.get(key).is_some_and(|entry| {
                    container_quiescent
                        && info.is_some_and(|sc| {
                            let size_matches = entry.rendered_bounds_size == (0.0, 0.0)
                                || ((sc.bounds[2] - entry.rendered_bounds_size.0).abs() < 0.5
                                    && (sc.bounds[3] - entry.rendered_bounds_size.1).abs() < 0.5);
                            entry.is_valid(sc.offset, container_epoch) && size_matches
                        })
                });
                if !cache_still_valid
                    && let Some(entry) = self.content_layer_cache.get_mut(key)
                    && entry.target.is_some()
                {
                    if let Some(old_target) = entry.target.take()
                        && self.recycled_scroll_targets.len() < 16
                    {
                        self.recycled_scroll_targets.push(old_target);
                    }
                    entry.quiescent = false;
                    entry.rtt_items.clear();
                    entry.texture_stamps.clear();
                    entry.has_dynamic_texture = false;
                    entry.fidelity = crate::compositor::FidelityReport::default();
                    #[cfg(feature = "text")]
                    {
                        entry.edit_text.clear();
                        self.state.text.edit_text_in_containers.remove(key.as_str());
                    }
                    dropped_stale_targets = true;
                }
            }
        }

        if dropped_stale_targets && let Some(resources) = self.resources.as_ref() {
            resources.blit_pipeline.clear_bind_group_cache();
        }

        Ok(CollectedScrollTargets {
            keys: scroll_keys,
            rtt_targets: scroll_rtt_targets,
            strip_plans,
            active_sizes,
        })
    }

    /// Returns true if any quad group or text band inside scroll container `key`
    /// uses effects that cannot safely copy prior RTT pixels across a seam
    /// (backdrop blur, filter layer, isolated layer, vibrant text, or
    /// time/cursor-reactive materials).
    fn scroll_container_has_complex_arm(&self, prepared: &PreparedClippedFrame, key: &str) -> bool {
        let materials = self.resources.as_ref().map(|r| &r.materials);
        for gr in &prepared.group_ranges {
            if gr.scroll_container_key.as_deref() != Some(key) {
                continue;
            }
            if gr.has_backdrop() || gr.filter.is_some() || gr.isolated_layer.is_some() {
                return true;
            }
            if let Some(materials) = materials {
                let start = gr.content_start() as usize;
                let end =
                    (start + gr.content_count() as usize).min(self.state.scaled_quad_buffer.len());
                for inst in &self.state.scaled_quad_buffer[start..end] {
                    if inst.get_blend_mode() != crate::api::BlendMode::Normal {
                        return true;
                    }
                    if let Some(mat) = materials.get(inst.material_id)
                        && (mat.is_cursor_reactive() || mat.is_time_animated())
                    {
                        return true;
                    }
                }
            }
        }
        #[cfg(feature = "text")]
        if let Some((_, bands)) = prepared.text_plan.scroll.iter().find(|(k, _)| k == key) {
            for band in bands {
                if band
                    .runs()
                    .iter()
                    .any(|run| !matches!(run, crate::compositor::clip_planning::TextRun::Glyphs(_)))
                {
                    return true;
                }
            }
        }
        false
    }

    /// Resolves screen-transition RTT targets up front so damage planning and
    /// rendering share the same target list and targets stay alive until the
    /// final composite.
    fn resolve_screen_targets<'a>(
        &mut self,
        device: &wgpu::Device,
        surface_format: wgpu::TextureFormat,
        fitted_screens: &'a [ScreenComposite],
        screen_rtt_geometry: &HashMap<u8, RttGeometry>,
        screen_snapshot_hits: &HashMap<u8, Arc<ViewTreeTarget>>,
    ) -> Result<Vec<ScreenTarget<'a>>, CompositorError> {
        if fitted_screens.is_empty()
            && self.screen_snapshots.clear()
            && let Some(resources) = self.resources.as_ref()
        {
            resources.blit_pipeline.clear_bind_group_cache();
        }

        let mut allocated_any = false;
        let mut screen_targets = Vec::with_capacity(fitted_screens.len());
        for composite in fitted_screens {
            let Some((origin, (tex_w, tex_h))) = screen_rtt_geometry.get(&composite.layer).copied()
            else {
                continue;
            };
            let key = SnapshotKey {
                content: composite.content_key,
                physical_size: (tex_w, tex_h),
            };
            let (target, rendered) = match screen_snapshot_hits.get(&composite.layer) {
                Some(target) => (Arc::clone(target), true),
                None => {
                    allocated_any = true;
                    let target = ViewTreeTarget::new(device, surface_format, tex_w, tex_h)
                        .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;
                    #[cfg_attr(target_arch = "wasm32", allow(clippy::arc_with_non_send_sync))]
                    let target = Arc::new(target);
                    (target, false)
                }
            };
            screen_targets.push((composite, origin, (tex_w, tex_h), target, rendered, key));
        }
        if allocated_any && let Some(resources) = self.resources.as_ref() {
            resources.blit_pipeline.clear_bind_group_cache();
        }
        Ok(screen_targets)
    }

    /// On a clean (skipped) scene frame, keeps live `LayerFilterCache` entries
    /// pinned so `end_frame` does not age them out while the persistent scene
    /// still displays them.
    fn pin_cached_scene_filter_layers(
        &mut self,
        group_ranges: &[ClippedGroupRange],
        direct_scroll_keys: &HashSet<String>,
    ) {
        for gr in group_ranges {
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

    /// Phase 0b: renders each fresh scroll container into its offscreen RTT,
    /// updates cache metadata, invalidates stale direct-scroll targets, and
    /// re-files edited text for cache-served containers.
    #[allow(clippy::too_many_arguments)]
    fn render_fresh_scroll_containers(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        prepared: &PreparedClippedFrame,
        scroll_keys: &[String],
        scroll_rtt_targets: &[ScrollRttTarget],
        scroll_strip_plans: &HashMap<String, ScrollStripPlan>,
        scroll_active_sizes: &HashMap<String, (u32, u32)>,
        scroll_rtt_damage: &HashMap<String, DamageRegion>,
        textures: Option<&TextureManager>,
        rebuild_counter: u64,
        quiescent: bool,
        layer_backdrop_cache: ClippedBackdropCache<'_>,
    ) -> Result<(), CompositorError> {
        let mut targets_changed = false;
        for (key, target, origin) in scroll_rtt_targets {
            let fidelity_before_rtt = self.state.fidelity;
            let strip_plan = scroll_strip_plans.get(key.as_str());
            let in_place_dirty = if strip_plan.is_some() {
                None
            } else {
                scroll_rtt_damage.get(key).copied()
            };
            let skip_gpu_render =
                strip_plan.is_none() && in_place_dirty.is_some_and(|d| d.is_empty());

            if let Some(plan) = strip_plan {
                encoder.copy_texture_to_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &plan.src_target.texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d {
                            x: plan.copy.src_origin[0],
                            y: plan.copy.src_origin[1],
                            z: 0,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::TexelCopyTextureInfo {
                        texture: &target.texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d {
                            x: plan.copy.dst_origin[0],
                            y: plan.copy.dst_origin[1],
                            z: 0,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::Extent3d {
                        width: plan.copy.copy_size[0],
                        height: plan.copy.copy_size[1],
                        depth_or_array_layers: 1,
                    },
                );

                if plan.copy.strip_count > 0 {
                    let rtt_frame_bind_group = {
                        let resources = self
                            .resources
                            .as_mut()
                            .ok_or(CompositorError::NotInitialized)?;
                        let rtt_uniforms = prepared
                            .frame_uniforms
                            .for_rtt([target.width as f32, target.height as f32], *origin);
                        resources.sdf_pipeline.create_frame_bind_group_staged(
                            &prepared.device,
                            encoder,
                            &mut resources.staging_uploader,
                            &rtt_uniforms,
                            None,
                        )
                    };

                    let container_text_bands = prepared
                        .text_plan
                        .scroll
                        .iter()
                        .find(|(k, _)| k == key)
                        .map(|(_, bands)| bands.as_slice())
                        .unwrap_or(&[]);
                    let num_container_bands = container_text_bands.len().max(
                        prepared
                            .phases
                            .phase_cuts
                            .scroll
                            .get(key)
                            .map(|c| c.len() + 1)
                            .unwrap_or(1),
                    );

                    for &strip_sc in &plan.copy.strips[..plan.copy.strip_count] {
                        if let Some(resources) = self.resources.as_ref() {
                            resources.blit_pipeline.encode_scissored_clear_pooled(
                                encoder,
                                &prepared.queue,
                                &prepared.device,
                                &target.view,
                                wgpu::Color::TRANSPARENT,
                                strip_sc,
                                target.width,
                                target.height,
                            );
                        }
                        for band in 0..num_container_bands {
                            let band_marker = band as u32;
                            let has_band_quads = prepared.group_ranges.iter().any(|gr| {
                                gr.scroll_container_key.as_deref() == Some(key.as_str())
                                    && gr.z_band == band_marker
                            });
                            let band_text = container_text_bands.get(band);
                            let band_deco = prepared
                                .scroll_decos
                                .get(key.as_str())
                                .and_then(|v| v.get(band))
                                .copied()
                                .unwrap_or_default();
                            let fused_band_text =
                                (band_deco.under_count == 0).then_some(band_text).flatten();
                            let consumed = if has_band_quads {
                                self.render_groups_to_layer_target(
                                    encoder,
                                    target,
                                    |gr| {
                                        gr.scroll_container_key.as_deref() == Some(key.as_str())
                                            && gr.z_band == band_marker
                                    },
                                    false,
                                    &prepared.group_ranges,
                                    &rtt_frame_bind_group,
                                    *origin,
                                    prepared.phases.needs_stencil,
                                    textures,
                                    &prepared.frame_uniforms,
                                    prepared.scale,
                                    Some(layer_backdrop_cache),
                                    fused_band_text,
                                    Some(strip_sc),
                                )?
                            } else {
                                0
                            };

                            if band_deco.under_count > 0 {
                                self.draw_decoration_quads_to(
                                    encoder,
                                    &target.view,
                                    (target.width, target.height),
                                    &rtt_frame_bind_group,
                                    textures,
                                    Some(strip_sc),
                                    band_deco.under_start,
                                    band_deco.under_count,
                                    "Lumina Scroll Span Background Pass",
                                    "scroll_span_background",
                                )?;
                            }

                            #[cfg(feature = "text")]
                            if let Some(band_text) = band_text {
                                self.draw_text_runs_from(
                                    &prepared.device,
                                    &prepared.queue,
                                    encoder,
                                    &target.view,
                                    band_text,
                                    target.width,
                                    target.height,
                                    *origin,
                                    Some(strip_sc),
                                    consumed,
                                )?;
                            }
                            #[cfg(not(feature = "text"))]
                            let _ = consumed;

                            if band_deco.over_count > 0 {
                                self.draw_decoration_quads_to(
                                    encoder,
                                    &target.view,
                                    (target.width, target.height),
                                    &rtt_frame_bind_group,
                                    textures,
                                    Some(strip_sc),
                                    band_deco.over_start,
                                    band_deco.over_count,
                                    "Lumina Scroll Edit Decoration Pass",
                                    "scroll_edit_decoration",
                                )?;
                            }
                        }
                    }
                }
            } else if !skip_gpu_render {
                let rtt_frame_bind_group = {
                    let resources = self
                        .resources
                        .as_mut()
                        .ok_or(CompositorError::NotInitialized)?;
                    let rtt_uniforms = prepared
                        .frame_uniforms
                        .for_rtt([target.width as f32, target.height as f32], *origin);
                    resources.sdf_pipeline.create_frame_bind_group_staged(
                        &prepared.device,
                        encoder,
                        &mut resources.staging_uploader,
                        &rtt_uniforms,
                        None,
                    )
                };

                let container_text_bands = prepared
                    .text_plan
                    .scroll
                    .iter()
                    .find(|(k, _)| k == key)
                    .map(|(_, bands)| bands.as_slice())
                    .unwrap_or(&[]);
                let num_container_bands = container_text_bands.len().max(
                    prepared
                        .phases
                        .phase_cuts
                        .scroll
                        .get(key)
                        .map(|c| c.len() + 1)
                        .unwrap_or(1),
                );

                let (mut rtt_cleared, layer_scissor) = match in_place_dirty {
                    Some(dirty) if !dirty.is_full_viewport(target.width, target.height) => {
                        let sc = dirty.rect_array();
                        if let Some(resources) = self.resources.as_ref() {
                            resources.blit_pipeline.encode_scissored_clear_pooled(
                                encoder,
                                &prepared.queue,
                                &prepared.device,
                                &target.view,
                                wgpu::Color::TRANSPARENT,
                                sc,
                                target.width,
                                target.height,
                            );
                        }
                        (true, Some(sc))
                    }
                    _ => (false, None),
                };

                for band in 0..num_container_bands {
                    let band_marker = band as u32;
                    let has_band_quads = prepared.group_ranges.iter().any(|gr| {
                        gr.scroll_container_key.as_deref() == Some(key.as_str())
                            && gr.z_band == band_marker
                    });

                    let band_text = container_text_bands.get(band);
                    let band_deco = prepared
                        .scroll_decos
                        .get(key.as_str())
                        .and_then(|v| v.get(band))
                        .copied()
                        .unwrap_or_default();
                    let fused_band_text =
                        (band_deco.under_count == 0).then_some(band_text).flatten();
                    let consumed = if has_band_quads {
                        let c = self.render_groups_to_layer_target(
                            encoder,
                            target,
                            |gr| {
                                gr.scroll_container_key.as_deref() == Some(key.as_str())
                                    && gr.z_band == band_marker
                            },
                            !rtt_cleared,
                            &prepared.group_ranges,
                            &rtt_frame_bind_group,
                            *origin,
                            prepared.phases.needs_stencil,
                            textures,
                            &prepared.frame_uniforms,
                            prepared.scale,
                            Some(layer_backdrop_cache),
                            fused_band_text,
                            layer_scissor,
                        )?;
                        rtt_cleared = true;
                        c
                    } else {
                        if !rtt_cleared {
                            let _clear_pass =
                                encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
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
                        0
                    };

                    if band_deco.under_count > 0 {
                        self.draw_decoration_quads_to(
                            encoder,
                            &target.view,
                            (target.width, target.height),
                            &rtt_frame_bind_group,
                            textures,
                            layer_scissor,
                            band_deco.under_start,
                            band_deco.under_count,
                            "Lumina Scroll Span Background Pass",
                            "scroll_span_background",
                        )?;
                    }

                    #[cfg(feature = "text")]
                    if let Some(band_text) = band_text {
                        self.draw_text_runs_from(
                            &prepared.device,
                            &prepared.queue,
                            encoder,
                            &target.view,
                            band_text,
                            target.width,
                            target.height,
                            *origin,
                            layer_scissor,
                            consumed,
                        )?;
                    }
                    #[cfg(not(feature = "text"))]
                    let _ = consumed;

                    if band_deco.over_count > 0 {
                        self.draw_decoration_quads_to(
                            encoder,
                            &target.view,
                            (target.width, target.height),
                            &rtt_frame_bind_group,
                            textures,
                            layer_scissor,
                            band_deco.over_start,
                            band_deco.over_count,
                            "Lumina Scroll Edit Decoration Pass",
                            "scroll_edit_decoration",
                        )?;
                    }
                }
            }

            let (texture_stamps, has_dynamic_texture) = {
                use crate::backend::textures::TextureStampWatch;
                let mut stamps: Vec<(u32, u64, std::sync::Arc<std::sync::atomic::AtomicU64>)> =
                    Vec::new();
                let mut has_dynamic = false;
                if let Some(resources) = self.resources.as_ref() {
                    for gr in prepared
                        .group_ranges
                        .iter()
                        .filter(|gr| gr.scroll_container_key.as_deref() == Some(key.as_str()))
                    {
                        for stratum in &gr.strata {
                            let start = stratum.start as usize;
                            let end = (stratum.start + stratum.count) as usize;
                            for inst in &self.state.scaled_quad_buffer[start..end] {
                                let Some(mat) = resources.materials.get(inst.material_id) else {
                                    continue;
                                };
                                if mat.texture_id == 0 || mat.texture_blend <= 0.0 {
                                    continue;
                                }
                                match textures.map(|tm| {
                                    tm.texture_stamp_watch(crate::api::TextureId(mat.texture_id))
                                }) {
                                    Some(TextureStampWatch::None) => {}
                                    Some(TextureStampWatch::Versioned {
                                        id,
                                        generation,
                                        counter,
                                    }) => {
                                        if !stamps.iter().any(|(seen, _, _)| *seen == id) {
                                            stamps.push((id, generation, counter));
                                        }
                                    }
                                    Some(TextureStampWatch::Dynamic) | None => {
                                        has_dynamic = true;
                                    }
                                }
                            }
                        }
                    }
                }
                (stamps, has_dynamic)
            };

            let rtt_fidelity_delta = self.state.fidelity.saturating_sub(&fidelity_before_rtt);
            let container_epoch = self.content_layer_cache.epoch_for(key, rebuild_counter);
            let container_quiescent = self.content_layer_cache.is_frame_quiescent(key, quiescent);
            let entry = self.content_layer_cache.get_or_create(key);
            if !skip_gpu_render {
                let mut container_fidelity = prepared
                    .scroll_fidelity
                    .get(key.as_str())
                    .copied()
                    .unwrap_or_default();
                container_fidelity.merge(&rtt_fidelity_delta);
                entry.fidelity = container_fidelity;
            }
            entry.texture_stamps = texture_stamps;
            entry.has_dynamic_texture = has_dynamic_texture;
            if !entry
                .target
                .as_ref()
                .is_some_and(|prev| Arc::ptr_eq(prev, target))
            {
                targets_changed = true;
            }
            entry.target = Some(Arc::clone(target));
            let (rendered_offset, bounds_origin, bounds_size, coverage) = prepared
                .fitted_scroll_infos
                .iter()
                .find(|sc| sc.key == *key)
                .map(|sc| {
                    (
                        sc.offset,
                        (sc.bounds[0], sc.bounds[1]),
                        (sc.bounds[2], sc.bounds[3]),
                        sc.overscan,
                    )
                })
                .unwrap_or(((0.0, 0.0), (0.0, 0.0), (0.0, 0.0), [0.0; 4]));
            entry.rendered_bounds_size = bounds_size;
            entry.rendered_scale = prepared.scale;
            entry.rendered_active_size = scroll_active_sizes
                .get(key.as_str())
                .copied()
                .unwrap_or((target.width, target.height));
            entry.mark_rendered(
                rendered_offset,
                bounds_origin,
                coverage,
                container_epoch,
                container_quiescent && !prepared.single_use_scroll.contains(key.as_str()),
            );
            #[cfg(feature = "text")]
            {
                let fresh_edit_text = self.state.text.edit_text_in_containers.remove(key.as_str());
                if !skip_gpu_render {
                    entry.edit_text = fresh_edit_text.unwrap_or_default();
                } else if let Some(fresh) = fresh_edit_text {
                    entry.edit_text = fresh;
                }
            }
            if let Some(plan) = strip_plan
                && self.recycled_scroll_targets.len() < 16
            {
                self.recycled_scroll_targets
                    .push(Arc::clone(&plan.src_target));
            }
        }

        // Keep a non-validating cache entry for every direct-to-scene scroll
        // container so nesting rules prevent cached ancestors from skipping it,
        // and recycle any stale RTT texture into the 1-frame pool.
        let mut dropped_direct_targets = false;
        for key in &prepared.direct_scroll_keys {
            let entry = self.content_layer_cache.get_or_create(key);
            if let Some(old_target) = entry.target.take() {
                if self.recycled_scroll_targets.len() < 16 {
                    self.recycled_scroll_targets.push(old_target);
                }
                dropped_direct_targets = true;
            }
            entry.quiescent = false;
            entry.rtt_items.clear();
            entry.texture_stamps.clear();
            entry.has_dynamic_texture = false;
            entry.fidelity = crate::compositor::FidelityReport::default();
            #[cfg(feature = "text")]
            {
                entry.edit_text.clear();
                self.state.text.edit_text_in_containers.remove(key.as_str());
            }
        }

        // For cache-served scroll containers, replay their recorded fidelity
        // drops/degradations into this frame's report and (with `text`) re-file
        // edited text records so click-to-position, IME anchors, and
        // accessibility see current positions.
        for key in scroll_keys {
            if scroll_rtt_targets
                .iter()
                .any(|(rendered, _, _)| rendered == key)
            {
                continue;
            }
            let (Some(entry), Some(info)) = (
                self.content_layer_cache.get(key),
                prepared
                    .fitted_scroll_infos
                    .iter()
                    .find(|sc| sc.key == *key),
            ) else {
                continue;
            };
            if entry.target.is_none() {
                continue;
            }
            let served_fidelity = entry.fidelity;
            self.state.fidelity.merge(&served_fidelity);
            #[cfg(feature = "text")]
            {
                let (dx, dy) = entry.served_shift(
                    info.offset,
                    (info.bounds[0], info.bounds[1]),
                    prepared.scale,
                );
                for record in &entry.edit_text {
                    record.moved(dx, dy).file(&mut self.state);
                }
            }
            #[cfg(not(feature = "text"))]
            let _ = info;
        }

        // Clear blit bind group cache after replacing/dropping RTT targets.
        if (targets_changed || dropped_direct_targets)
            && let Some(resources) = self.resources.as_ref()
        {
            resources.blit_pipeline.clear_bind_group_cache();
        }
        Ok(())
    }

    /// Draws a contiguous range of text decoration quads (span backgrounds
    /// before text, or carets/selections after text) into `scene_view`.
    #[allow(clippy::too_many_arguments)]
    fn draw_decoration_quads(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        prepared: &PreparedClippedFrame,
        textures: Option<&TextureManager>,
        text_scissor_rect: Option<[u32; 4]>,
        start: u32,
        count: u32,
        pass_label: &'static str,
        capture_phase: &'static str,
    ) -> Result<(), CompositorError> {
        self.draw_decoration_quads_to(
            encoder,
            &prepared.scene_view,
            (prepared.width, prepared.height),
            &prepared.frame_bind_group,
            textures,
            text_scissor_rect,
            start,
            count,
            pass_label,
            capture_phase,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_decoration_quads_to(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target_view: &wgpu::TextureView,
        target_size: (u32, u32),
        frame_bind_group: &wgpu::BindGroup,
        textures: Option<&TextureManager>,
        scissor_rect: Option<[u32; 4]>,
        start: u32,
        count: u32,
        pass_label: &'static str,
        capture_phase: &'static str,
    ) -> Result<(), CompositorError> {
        if count == 0 {
            return Ok(());
        }
        let scissor = scissor_rect.and_then(|[x, y, sw, sh]| {
            crate::compositor::clamp_scissor_rect(x, y, sw, sh, target_size.0, target_size.1)
        });
        if scissor_rect.is_some() && scissor.is_none() {
            return Ok(());
        }

        let resources = self
            .resources
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(pass_label),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target_view,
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

        if let Some((cx, cy, cw, ch)) = scissor {
            render_pass.set_scissor_rect(cx, cy, cw, ch);
        }
        render_pass.set_pipeline(resources.sdf_pipeline.pipeline());
        render_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
        render_pass.set_bind_group(2, frame_bind_group, &[]);
        render_pass.set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));

        let draws = crate::compositor::texture_batching::draw_textured_instances(
            &mut render_pass,
            &resources.background_buffer,
            &self.state.scaled_quad_buffer,
            start,
            count,
            &resources.materials,
            textures,
            None,
            resources.sdf_pipeline.dummy_texture_bind_group(),
        );
        drop(render_pass);
        self.record_capture_phase(capture_phase, draws, count, target_size);
        Ok(())
    }

    /// Phase 0c + upper main z-bands: composites scroll containers, span
    /// backgrounds, main text, lifted bands above 0, and edit decorations.
    #[allow(clippy::too_many_arguments)]
    fn render_main_scene_bands(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        prepared: &PreparedClippedFrame,
        scroll_keys: &[String],
        textures: Option<&TextureManager>,
        scene_backdrop_cache: ClippedBackdropCache<'_>,
        scene_scissor: Option<PhysicalDamage>,
        text_scissor_rect: Option<[u32; 4]>,
    ) -> Result<(), CompositorError> {
        let container_band = |key: &str| -> u32 {
            prepared
                .fitted_scroll_infos
                .iter()
                .find(|sc| sc.key == key)
                .map(|sc| {
                    crate::compositor::z_band::band_of(
                        &prepared.phases.phase_cuts.main,
                        crate::compositor::z_band::ZOrder::new(sc.z, sc.call_order),
                    )
                })
                .unwrap_or(0)
        };

        self.render_or_blit_scroll_containers(
            encoder,
            &prepared.device,
            &prepared.scene_view,
            scroll_keys.iter().filter(|key| container_band(key) == 0),
            &prepared.direct_scroll_keys,
            &prepared.group_ranges,
            &prepared.text_plan,
            &prepared.scroll_decos,
            &prepared.phases.phase_cuts,
            &prepared.frame_bind_group,
            &prepared.fitted_scroll_infos,
            prepared.scale,
            prepared.width,
            prepared.height,
            &prepared.frame_uniforms,
            textures,
            prepared.phases.needs_stencil,
            scene_backdrop_cache,
            scene_scissor,
            text_scissor_rect,
        )?;

        let band0_deco = prepared
            .phase_decos
            .first()
            .and_then(|bands| bands.first())
            .copied()
            .unwrap_or_default();

        self.draw_decoration_quads(
            encoder,
            prepared,
            textures,
            text_scissor_rect,
            band0_deco.under_start,
            band0_deco.under_count,
            "Lumina Span Background Pass",
            "span_background",
        )?;

        self.draw_clipped_text_phase(
            &prepared.device,
            encoder,
            &prepared.scene_view,
            &prepared.text_plan.bands[0][0],
            prepared.width,
            prepared.height,
            text_scissor_rect,
        )?;

        self.draw_decoration_quads(
            encoder,
            prepared,
            textures,
            text_scissor_rect,
            band0_deco.over_start,
            band0_deco.over_count,
            "Lumina Edit Decoration Pass",
            "edit_decoration",
        )?;

        for (band_marker, band_text) in (0u32..).zip(&prepared.text_plan.bands[0]).skip(1) {
            let band_deco = prepared
                .phase_decos
                .first()
                .and_then(|bands| bands.get(band_marker as usize))
                .copied()
                .unwrap_or_default();
            let has_band_scroll = scroll_keys
                .iter()
                .any(|key| container_band(key) == band_marker);
            let consumed = self.render_clipped_quad_groups(
                encoder,
                &prepared.scene_view,
                &prepared.group_ranges,
                wgpu::LoadOp::Load,
                &prepared.frame_bind_group,
                prepared.width,
                prepared.height,
                prepared.scale,
                &prepared.frame_uniforms,
                textures,
                prepared.phases.needs_stencil,
                Some(scene_backdrop_cache),
                (!has_band_scroll && band_deco.under_count == 0).then_some(band_text),
                text_scissor_rect,
                |gr| {
                    gr.overlay_index.is_none()
                        && gr.screen_layer.is_none()
                        && !gr.shared_element
                        && gr.scroll_container_key.is_none()
                        && gr.z_band == band_marker
                },
            )?;
            if has_band_scroll {
                self.render_or_blit_scroll_containers(
                    encoder,
                    &prepared.device,
                    &prepared.scene_view,
                    scroll_keys
                        .iter()
                        .filter(|key| container_band(key) == band_marker),
                    &prepared.direct_scroll_keys,
                    &prepared.group_ranges,
                    &prepared.text_plan,
                    &prepared.scroll_decos,
                    &prepared.phases.phase_cuts,
                    &prepared.frame_bind_group,
                    &prepared.fitted_scroll_infos,
                    prepared.scale,
                    prepared.width,
                    prepared.height,
                    &prepared.frame_uniforms,
                    textures,
                    prepared.phases.needs_stencil,
                    scene_backdrop_cache,
                    scene_scissor,
                    text_scissor_rect,
                )?;
            }
            self.draw_decoration_quads(
                encoder,
                prepared,
                textures,
                text_scissor_rect,
                band_deco.under_start,
                band_deco.under_count,
                "Lumina Span Background Pass",
                "span_background",
            )?;
            self.draw_clipped_text_phase_from(
                &prepared.device,
                encoder,
                &prepared.scene_view,
                band_text,
                prepared.width,
                prepared.height,
                text_scissor_rect,
                consumed,
            )?;
            self.draw_decoration_quads(
                encoder,
                prepared,
                textures,
                text_scissor_rect,
                band_deco.over_start,
                band_deco.over_count,
                "Lumina Edit Decoration Pass",
                "edit_decoration",
            )?;
        }

        Ok(())
    }

    /// Renders uncached transition screens into their offscreen targets and
    /// composites every screen back to front when `draw_scene_passes` is true.
    #[allow(clippy::too_many_arguments)]
    fn render_screen_layers(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        prepared: &PreparedClippedFrame,
        screen_targets: &[ScreenTarget<'_>],
        textures: Option<&TextureManager>,
        draw_scene_passes: bool,
        layer_backdrop_cache: ClippedBackdropCache<'_>,
        scene_scissor: Option<PhysicalDamage>,
    ) -> Result<(), CompositorError> {
        for (composite, origin, (tex_w, tex_h), target, already_rendered, key) in screen_targets {
            let (origin, tex_w, tex_h) = (*origin, *tex_w, *tex_h);

            if *already_rendered {
                if draw_scene_passes {
                    self.composite_screen(
                        &prepared.device,
                        encoder,
                        target,
                        composite,
                        origin,
                        (tex_w, tex_h),
                        &prepared.scene_view,
                        prepared.scale,
                        prepared.width,
                        prepared.height,
                        scene_scissor,
                    );
                }
                continue;
            }

            let screen_frame_bind_group = {
                let resources = self
                    .resources
                    .as_mut()
                    .ok_or(CompositorError::NotInitialized)?;
                let uniforms = prepared
                    .frame_uniforms
                    .for_rtt([tex_w as f32, tex_h as f32], origin);
                resources.sdf_pipeline.create_frame_bind_group_staged(
                    &prepared.device,
                    encoder,
                    &mut resources.staging_uploader,
                    &uniforms,
                    None,
                )
            };

            let layer_marker = composite.layer;
            let phase = 1 + layer_marker as usize;
            let mut cleared = false;
            #[cfg_attr(not(feature = "text"), allow(unused_variables))]
            for (band_marker, band_text) in (0u32..).zip(&prepared.text_plan.bands[phase]) {
                let band_deco = prepared
                    .phase_decos
                    .get(phase)
                    .and_then(|bands| bands.get(band_marker as usize))
                    .copied()
                    .unwrap_or_default();
                let has_band_quads = prepared
                    .group_ranges
                    .iter()
                    .any(|gr| gr.screen_layer == Some(layer_marker) && gr.z_band == band_marker);

                let consumed = if has_band_quads {
                    let c = self.render_groups_to_layer_target(
                        encoder,
                        target,
                        |gr| gr.screen_layer == Some(layer_marker) && gr.z_band == band_marker,
                        !cleared,
                        &prepared.group_ranges,
                        &screen_frame_bind_group,
                        origin,
                        prepared.phases.needs_stencil,
                        textures,
                        &prepared.frame_uniforms,
                        prepared.scale,
                        Some(layer_backdrop_cache),
                        (band_deco.under_count == 0).then_some(band_text),
                        None,
                    )?;
                    cleared = true;
                    c
                } else {
                    if !cleared {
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
                    0
                };

                self.draw_decoration_quads_to(
                    encoder,
                    &target.view,
                    (tex_w, tex_h),
                    &screen_frame_bind_group,
                    textures,
                    None,
                    band_deco.under_start,
                    band_deco.under_count,
                    "Lumina Screen Span Background Pass",
                    "screen_span_background",
                )?;

                #[cfg(feature = "text")]
                self.draw_text_runs_from(
                    &prepared.device,
                    &prepared.queue,
                    encoder,
                    &target.view,
                    band_text,
                    tex_w,
                    tex_h,
                    origin,
                    None,
                    consumed,
                )?;
                #[cfg(not(feature = "text"))]
                let _ = consumed;

                self.draw_decoration_quads_to(
                    encoder,
                    &target.view,
                    (tex_w, tex_h),
                    &screen_frame_bind_group,
                    textures,
                    None,
                    band_deco.over_start,
                    band_deco.over_count,
                    "Lumina Screen Edit Decoration Pass",
                    "screen_edit_decoration",
                )?;
            }

            if composite.cacheable {
                self.screen_snapshots
                    .insert(composite.layer, Arc::clone(target), *key);
            } else {
                self.screen_snapshots.remove(composite.layer);
            }
            if draw_scene_passes {
                self.composite_screen(
                    &prepared.device,
                    encoder,
                    target,
                    composite,
                    origin,
                    (tex_w, tex_h),
                    &prepared.scene_view,
                    prepared.scale,
                    prepared.width,
                    prepared.height,
                    scene_scissor,
                );
            }
        }
        Ok(())
    }

    /// Renders the shared-element morph phase and every overlay phase (tree
    /// overlays plus the lifted `RenderLayer::Overlay` phase), interleaved per z-band.
    #[allow(clippy::too_many_arguments)]
    fn render_shared_and_overlay_phases(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        prepared: &PreparedClippedFrame,
        textures: Option<&TextureManager>,
        scene_backdrop_cache: ClippedBackdropCache<'_>,
        text_scissor_rect: Option<[u32; 4]>,
    ) -> Result<(), CompositorError> {
        if prepared.phases.has_shared_phase {
            let phase = 1 + prepared.phases.num_screen_layers;
            for (band_marker, band_text) in (0u32..).zip(&prepared.text_plan.bands[phase]) {
                let band_deco = prepared
                    .phase_decos
                    .get(phase)
                    .and_then(|bands| bands.get(band_marker as usize))
                    .copied()
                    .unwrap_or_default();
                let consumed = self.render_clipped_quad_groups(
                    encoder,
                    &prepared.scene_view,
                    &prepared.group_ranges,
                    wgpu::LoadOp::Load,
                    &prepared.frame_bind_group,
                    prepared.width,
                    prepared.height,
                    prepared.scale,
                    &prepared.frame_uniforms,
                    textures,
                    prepared.phases.needs_stencil,
                    Some(scene_backdrop_cache),
                    (band_deco.under_count == 0).then_some(band_text),
                    text_scissor_rect,
                    |gr| gr.shared_element && gr.z_band == band_marker,
                )?;
                self.draw_decoration_quads(
                    encoder,
                    prepared,
                    textures,
                    text_scissor_rect,
                    band_deco.under_start,
                    band_deco.under_count,
                    "Lumina Shared Span Background Pass",
                    "shared_span_background",
                )?;
                self.draw_clipped_text_phase_from(
                    &prepared.device,
                    encoder,
                    &prepared.scene_view,
                    band_text,
                    prepared.width,
                    prepared.height,
                    text_scissor_rect,
                    consumed,
                )?;
                self.draw_decoration_quads(
                    encoder,
                    prepared,
                    textures,
                    text_scissor_rect,
                    band_deco.over_start,
                    band_deco.over_count,
                    "Lumina Shared Edit Decoration Pass",
                    "shared_edit_decoration",
                )?;
            }
        }

        for overlay_idx in 0..prepared.phases.num_overlays {
            let phase = 1
                + prepared.phases.num_screen_layers
                + prepared.phases.num_shared_phases
                + overlay_idx;
            for (band_marker, band_text) in (0u32..).zip(&prepared.text_plan.bands[phase]) {
                let band_deco = prepared
                    .phase_decos
                    .get(phase)
                    .and_then(|bands| bands.get(band_marker as usize))
                    .copied()
                    .unwrap_or_default();
                let consumed = self.render_clipped_quad_groups(
                    encoder,
                    &prepared.scene_view,
                    &prepared.group_ranges,
                    wgpu::LoadOp::Load,
                    &prepared.frame_bind_group,
                    prepared.width,
                    prepared.height,
                    prepared.scale,
                    &prepared.frame_uniforms,
                    textures,
                    prepared.phases.needs_stencil,
                    Some(scene_backdrop_cache),
                    (band_deco.under_count == 0).then_some(band_text),
                    text_scissor_rect,
                    |gr| gr.overlay_index == Some(overlay_idx) && gr.z_band == band_marker,
                )?;
                self.draw_decoration_quads(
                    encoder,
                    prepared,
                    textures,
                    text_scissor_rect,
                    band_deco.under_start,
                    band_deco.under_count,
                    "Lumina Overlay Span Background Pass",
                    "overlay_span_background",
                )?;
                self.draw_clipped_text_phase_from(
                    &prepared.device,
                    encoder,
                    &prepared.scene_view,
                    band_text,
                    prepared.width,
                    prepared.height,
                    text_scissor_rect,
                    consumed,
                )?;
                self.draw_decoration_quads(
                    encoder,
                    prepared,
                    textures,
                    text_scissor_rect,
                    band_deco.over_start,
                    band_deco.over_count,
                    "Lumina Overlay Edit Decoration Pass",
                    "overlay_edit_decoration",
                )?;
            }
        }
        Ok(())
    }

    /// Returns per-frame scratch targets and ages out idle filter-layer and
    /// scroll content-layer caches at the end of a clipped frame.
    fn finish_clipped_frame(&mut self, scroll_keys: &[String]) {
        let idle_scratch = crate::compositor::resources::IdleLimit::Texels(
            IDLE_SCRATCH_SCREENS * self.screen_texels(),
        );
        if let Some(resources) = self.resources.as_mut() {
            for pool in [
                resources.layer_filter_pool.as_mut(),
                resources.view_mask_pool.as_mut(),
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

        self.layer_filter_cache.end_frame(self.frame_number, 4);

        let mut dropped_scroll_targets = 0usize;
        if !self.content_layer_cache.is_empty() {
            let grace_texels = IDLE_SCROLL_CACHE_SCREENS * self.screen_texels();
            dropped_scroll_targets += self.content_layer_cache.retain_drawn_with_grace(
                scroll_keys,
                self.frame_number,
                IDLE_SCROLL_CACHE_FRAMES,
                grace_texels,
            );
        }
        if !self.recycled_scroll_targets.is_empty() {
            let recycle_budget = IDLE_SCRATCH_SCREENS * self.screen_texels();
            let mut total: u64 = self
                .recycled_scroll_targets
                .iter()
                .map(|t| t.texels())
                .sum();
            while total > recycle_budget && !self.recycled_scroll_targets.is_empty() {
                let removed = self.recycled_scroll_targets.remove(0);
                total = total.saturating_sub(removed.texels());
                dropped_scroll_targets += 1;
            }
        }
        if dropped_scroll_targets > 0
            && let Some(resources) = self.resources.as_ref()
        {
            resources.blit_pipeline.clear_bind_group_cache();
        }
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
        target: &ViewTreeTarget,
        composite: &ScreenComposite,
        origin: [f32; 2],
        tex_dims: (u32, u32),
        scene_view: &wgpu::TextureView,
        scale: f32,
        width: u32,
        height: u32,
        scene_scissor: Option<PhysicalDamage>,
    ) {
        let Some(resources) = self.resources.as_ref() else {
            return;
        };
        let inv_w = 1.0 / (tex_dims.0 as f32).max(1.0);
        let inv_h = 1.0 / (tex_dims.1 as f32).max(1.0);
        let source_rect = [
            (composite.bounds[0] * scale - origin[0]) * inv_w,
            (composite.bounds[1] * scale - origin[1]) * inv_h,
            (composite.bounds[2] * scale) * inv_w,
            (composite.bounds[3] * scale) * inv_h,
        ];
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
        let (sdf_clip_rect, corner_radii) = match composite.clip_rounded {
            Some(([rx, ry, rw, rh], radii)) => (
                Some([rx * scale, ry * scale, rw * scale, rh * scale]),
                [
                    radii[0] * scale,
                    radii[1] * scale,
                    radii[2] * scale,
                    radii[3] * scale,
                ],
            ),
            None => (None, [0.0; 4]),
        };
        let params = crate::backend::pipelines::BlitPositionedParams {
            source_premultiplied: true,
            source: &target.view,
            target: scene_view,
            source_rect,
            dest_rect,
            viewport_size: [width as f32, height as f32],
            opacity: composite.opacity,
            corner_radii,
            sdf_clip_rect,
            clear: false,
            scissor_rect,
        };
        if let Some(queue) = self.state.stored_queue.as_ref() {
            resources.blit_pipeline.encode_positioned_pooled(
                encoder,
                queue,
                device,
                &params,
                self.gpu_timestamps.as_ref(),
                "screen_composite",
            );
        } else {
            resources
                .blit_pipeline
                .encode_positioned(encoder, device, &params);
        }
    }
}
