//! Upfront CPU preparation and GPU buffer upload for [`Compositor::render_clipped_quads`].
//!
//! Runs before any render pass is encoded: fits transition screens and scroll
//! containers to device limits, converts quads and clip shapes, builds strata
//! and backdrop uniform slots, uploads compact instances and styles, and
//! accumulates the frame's clipped text plan.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use crate::api::{Color, Quad, Style};
use crate::backend::buffers::{NO_CLIP, QuadInstance, RenderLayer, physical_clip};
use crate::backend::pipelines::{SdfFrameUniforms, StencilMode};
use crate::backend::render_targets::{DepthStencilBuffer, DepthStencilMode};
use crate::backend::textures::{TextureManager, TextureStamp};
use crate::compositor::Compositor;
use crate::compositor::backdrop::{BackdropNeed, with_fallbacks};
use crate::compositor::clip_planning::*;
use crate::compositor::diagnostics::trace_quad_upload;
use crate::compositor::error::CompositorError;
#[cfg(feature = "text")]
use crate::compositor::layer_overlay::is_layer_overlay_text;
use crate::compositor::layer_overlay::{
    OverlayPhases, has_lifted_quads, kept_quads, releases_layer_overlay,
};
use crate::compositor::request::ScreenComposite;
use crate::compositor::resources::ViewTreeTarget;
use crate::layout::{
    AlphaMaskRegion, ClipRegion, ClippedQuadGroup, IsolatedLayer, ScrollContainerInfo,
};

/// Geometry map for an offscreen RTT: `(origin_in_physical_px, (width_px, height_px))`.
pub(super) type RttGeometry = ([f32; 2], (u32, u32));

/// Intermediate group produced by quad conversion and z-band splitting before
/// instances are accumulated into `scaled_quad_buffer`.
struct ConvertedGroup {
    clip_rect: Option<[f32; 4]>,
    clip_shapes: Vec<ClipRegion>,
    alpha_mask: Option<AlphaMaskRegion>,
    overlay_index: Option<usize>,
    screen_layer: Option<u8>,
    shared_element: bool,
    instances: Vec<QuadInstance>,
    scroll_container_key: Option<String>,
    filter: Option<FilterLayer>,
    isolated_layer: Option<IsolatedLayer>,
}

/// Phase counts and z-band cut positions derived from the frame's groups and text.
pub(super) struct ClippedPhaseSummary {
    pub needs_stencil: bool,
    pub overlays: OverlayPhases,
    pub num_overlays: usize,
    pub num_screen_layers: usize,
    pub has_shared_phase: bool,
    pub num_shared_phases: usize,
    pub phase_cuts: PhaseCuts,
}

/// All prepared CPU state, uploaded GPU buffers, and resolved targets needed
/// to encode a clipped frame's render passes.
pub(super) struct PreparedClippedFrame {
    pub phases: ClippedPhaseSummary,
    pub width: u32,
    pub height: u32,
    pub scale: f32,
    pub device: Arc<wgpu::Device>,
    pub queue: Arc<wgpu::Queue>,
    pub scene_view: wgpu::TextureView,
    pub fitted_screens: Vec<ScreenComposite>,
    pub screen_rtt_geometry: HashMap<u8, RttGeometry>,
    pub screen_snapshot_hits: HashMap<u8, Arc<ViewTreeTarget>>,
    pub fitted_scroll_infos: Vec<ScrollContainerInfo>,
    pub single_use_scroll: HashSet<String>,
    pub direct_scroll_keys: HashSet<String>,
    pub scroll_rtt_geometry: HashMap<String, RttGeometry>,
    pub group_ranges: Vec<ClippedGroupRange>,
    pub under_quad_start: u32,
    pub under_quad_count: u32,
    pub edit_quad_start: u32,
    pub edit_quad_count: u32,
    pub frame_uniforms: SdfFrameUniforms,
    pub frame_bind_group: wgpu::BindGroup,
    pub wgpu_clear_color: Option<wgpu::Color>,
    pub text_plan: ClippedTextPlan,
}

struct PreparedBackdrops {
    scroll_rtt_geometry: HashMap<String, RttGeometry>,
    screen_snapshot_hits: HashMap<u8, Arc<ViewTreeTarget>>,
}

struct ConvertedClippedGroups {
    converted_groups: Vec<ConvertedGroup>,
    clip_shape_instances: Vec<QuadInstance>,
    fitted_screens: Vec<ScreenComposite>,
    screen_rtt_geometry: HashMap<u8, RttGeometry>,
    fitted_scroll_infos: Vec<ScrollContainerInfo>,
    single_use_scroll: HashSet<String>,
    scroll_coverage_geometry: HashMap<String, RttGeometry>,
}

impl Compositor {
    /// Runs every upfront preparation step for a clipped frame: phase summary,
    /// device-limit fitting, quad/clip-shape conversion, GPU table sync,
    /// instance accumulation + upload, backdrop uniform prep, and text plan
    /// accumulation.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare_clipped_frame(
        &mut self,
        groups: &[ClippedQuadGroup],
        clear_color: Option<Color>,
        time: f64,
        textures: Option<&TextureManager>,
        scroll_containers: &[ScrollContainerInfo],
        screen_composites: &[ScreenComposite],
        cursor: Option<&crate::backend::cursors::CursorPosition>,
    ) -> Result<PreparedClippedFrame, CompositorError> {
        let phases = self.summarize_clipped_phases(groups, scroll_containers, screen_composites);

        let (width, height) = self.state.physical_size;
        let scale = self.state.scale_factor;
        let max_texture_dim = self
            .state
            .stored_device
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?
            .limits()
            .max_texture_dimension_2d;

        let mut converted = self.fit_and_convert_clipped_groups(
            groups,
            textures,
            scroll_containers,
            screen_composites,
            &phases,
            width,
            height,
            scale,
            max_texture_dim,
        );

        self.sync_clipped_tables_and_stencil(phases.needs_stencil)?;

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

        // Render the entire clipped path into a primary scene render target
        // instead of the caller's `target` parameter, then blit scene → target
        // as the final step. This target takes the destination's size and
        // format (unlike `render_targets.scene` which follows `resize`), so
        // the final scene→target copy is a verbatim pixel-for-pixel write.
        let scene_view = self.ensure_persistent_scene_target(&device, width, height)?;

        let needs_scaling = (scale - 1.0).abs() >= 0.001;

        let (mut group_ranges, direct_scroll_keys, max_z) = self.accumulate_clipped_group_ranges(
            converted.converted_groups,
            &converted.clip_shape_instances,
            &converted.fitted_scroll_infos,
            &phases.phase_cuts,
            scale,
            needs_scaling,
        )?;

        let (under_quad_start, under_quad_count, edit_quad_start, edit_quad_count) = self
            .append_decoration_quads_and_upload(
                &device,
                &queue,
                group_ranges.len() as u32,
                scale,
                needs_scaling,
                max_z,
            )?;

        // Prepare frame uniforms (steps cursor smoothing at most once per frame timestamp).
        let frame_uniforms = self.frame_uniforms([width as f32, height as f32], time, cursor);
        let frame_bind_group = {
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            resources
                .sdf_pipeline
                .create_frame_bind_group(&device, &frame_uniforms, None)
        };

        let PreparedBackdrops {
            scroll_rtt_geometry,
            screen_snapshot_hits,
        } = self.prepare_clipped_backdrops(
            &device,
            &queue,
            &mut group_ranges,
            &converted.fitted_screens,
            &converted.screen_rtt_geometry,
            converted.scroll_coverage_geometry,
            &direct_scroll_keys,
            &mut converted.single_use_scroll,
            scale,
            time,
            max_texture_dim,
            phases.needs_stencil,
        )?;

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

        // Build the frame's text plan: partition queued text between phases,
        // accumulate glyph instances into the shared buffers, and upload them
        // once. Without the `text` feature the plan is empty and the phase
        // loops run their quad passes unchanged.
        #[cfg(feature = "text")]
        let text_plan = self.accumulate_clipped_text(
            &queue,
            scale,
            phases.num_screen_layers,
            phases.has_shared_phase,
            phases.overlays,
            &phases.phase_cuts,
            &direct_scroll_keys,
            scroll_containers,
            &mut group_ranges,
        )?;
        #[cfg(not(feature = "text"))]
        let text_plan = ClippedTextPlan::empty(
            phases.phase_cuts.main.len() + 1,
            phases.num_screen_layers + phases.num_shared_phases + phases.num_overlays,
        );

        Ok(PreparedClippedFrame {
            phases,
            width,
            height,
            scale,
            device,
            queue,
            scene_view,
            fitted_screens: converted.fitted_screens,
            screen_rtt_geometry: converted.screen_rtt_geometry,
            screen_snapshot_hits,
            fitted_scroll_infos: converted.fitted_scroll_infos,
            single_use_scroll: converted.single_use_scroll,
            direct_scroll_keys,
            scroll_rtt_geometry,
            group_ranges,
            under_quad_start,
            under_quad_count,
            edit_quad_start,
            edit_quad_count,
            frame_uniforms,
            frame_bind_group,
            wgpu_clear_color,
            text_plan,
        })
    }

    fn summarize_clipped_phases(
        &self,
        groups: &[ClippedQuadGroup],
        scroll_containers: &[ScrollContainerInfo],
        screen_composites: &[ScreenComposite],
    ) -> ClippedPhaseSummary {
        let needs_stencil = groups.iter().any(|g| !g.clip_shapes.is_empty());

        // Count only groups that will actually emit a `ClippedGroupRange` —
        // a group whose quads all leave for the layer-overlay phase renders
        // nothing of its own.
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

        // Screen layers composite even when text-only or when all quads were
        // lifted into the shared-element phase, so take the union of groups
        // and `screen_composites`.
        let num_screen_layers = groups
            .iter()
            .filter(|g| !g.quads.is_empty() || g.filter.is_some())
            .filter_map(|g| g.screen_layer)
            .chain(screen_composites.iter().map(|c| c.layer))
            .map(|l| l as usize + 1)
            .max()
            .unwrap_or(0);

        let has_shared_phase = groups
            .iter()
            .filter(|g| kept_quads(g).next().is_some() || g.filter.is_some())
            .any(|g| g.shared_element);
        let num_shared_phases = usize::from(has_shared_phase);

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
            scroll: HashMap::new(),
        };

        ClippedPhaseSummary {
            needs_stencil,
            overlays,
            num_overlays,
            num_screen_layers,
            has_shared_phase,
            num_shared_phases,
            phase_cuts,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn fit_and_convert_clipped_groups(
        &mut self,
        groups: &[ClippedQuadGroup],
        textures: Option<&TextureManager>,
        scroll_containers: &[ScrollContainerInfo],
        screen_composites: &[ScreenComposite],
        phases: &ClippedPhaseSummary,
        width: u32,
        height: u32,
        scale: f32,
        max_texture_dim: u32,
    ) -> ConvertedClippedGroups {
        let texture_stamp = |id| textures.map_or(TextureStamp::None, |t| t.texture_stamp(id));
        let layer_cache_budget = self.layer_cache_budget();

        // Fit transition screens and scroll containers to the device up front so
        // `FilterLayer::plan` sees the same offscreen target bounds that the
        // layer passes render into (overscanned scroll targets and shifted
        // transition screens can extend outside the window viewport).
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

        let screen_rtt_geometry: HashMap<u8, RttGeometry> = fitted_screens
            .iter()
            .map(|sc| {
                let ox = (sc.bounds[0] * scale).floor();
                let oy = (sc.bounds[1] * scale).floor();
                let tw = (((sc.bounds[0] + sc.bounds[2]) * scale).ceil() - ox).max(1.0) as u32;
                let th = (((sc.bounds[1] + sc.bounds[3]) * scale).ceil() - oy).max(1.0) as u32;
                (sc.layer, ([ox, oy], (tw, th)))
            })
            .collect();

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
        let single_use_scroll: HashSet<String> = fitted_scroll
            .iter()
            .filter(|fitted| !fitted.reusable)
            .map(|fitted| fitted.info.key.clone())
            .collect();
        let fitted_scroll_infos: Vec<ScrollContainerInfo> = fitted_scroll
            .into_iter()
            .map(|fitted| fitted.info)
            .collect();

        let scroll_coverage_geometry: HashMap<String, RttGeometry> = fitted_scroll_infos
            .iter()
            .map(|sc| {
                let [cx, cy, cw, ch] = sc.bounds;
                let [ml, mt, mr, mb] = sc.overscan;
                let (ex, ey) = (cx - ml, cy - mt);
                let (ew, eh) = (cw + ml + mr, ch + mt + mb);
                let ox = (ex * scale).floor();
                let oy = (ey * scale).floor();
                let tw = (((ex + ew) * scale).ceil() - ox).max(1.0) as u32;
                let th = (((ey + eh) * scale).ceil() - oy).max(1.0) as u32;
                (sc.key.clone(), ([ox, oy], (tw, th)))
            })
            .collect();
        let scene_target_bounds = [0.0, 0.0, width as f32, height as f32];

        // Pre-plan consecutive filter spans so all member groups of one
        // `FilterRegion` share one RTT target, one composite-time ancestor
        // clip, and one combined cache key.
        let mut planned_filters: Vec<Option<FilterLayer>> = vec![None; groups.len()];
        {
            let mut i = 0;
            while i < groups.len() {
                let Some(first_filter) = groups[i].filter.as_ref() else {
                    i += 1;
                    continue;
                };
                let target_id = first_filter.identity();
                let overlay_index = groups[i].overlay_index;
                let screen_layer = groups[i].screen_layer;
                let shared_element = groups[i].shared_element;
                let scroll_key = groups[i].scroll_container_key.as_deref();
                let start = i;
                i += 1;
                while i < groups.len()
                    && groups[i].filter.as_ref().map(|f| f.identity()) == Some(target_id)
                    && groups[i].overlay_index == overlay_index
                    && groups[i].screen_layer == screen_layer
                    && groups[i].shared_element == shared_element
                    && groups[i].scroll_container_key.as_deref() == scroll_key
                {
                    i += 1;
                }
                let filter_target_bounds = scroll_key
                    .and_then(|k| scroll_coverage_geometry.get(k))
                    .or_else(|| screen_layer.and_then(|layer| screen_rtt_geometry.get(&layer)))
                    .map_or(scene_target_bounds, |&([ox, oy], (tw, th))| {
                        [ox, oy, tw as f32, th as f32]
                    });
                if let Some(span_layers) = FilterLayer::plan_span(
                    &groups[start..i],
                    scale,
                    filter_target_bounds,
                    max_texture_dim,
                    layer_cache_budget,
                    texture_stamp,
                ) {
                    for (slot, layer) in planned_filters[start..i].iter_mut().zip(span_layers) {
                        *slot = Some(layer);
                    }
                }
            }
        }

        let mut converted_groups = Vec::with_capacity(groups.len());

        for (group, filter) in groups.iter().zip(planned_filters) {
            let mut instances = self.convert_quads(&group.quads);

            // Alpha-mask and isolated groups clip nothing (NO_CLIP): the
            // alpha-mask RTT path applies its own scissor rects. Inside a
            // filter layer, ancestor clips wait for Pass 3 ("filter first,
            // ancestor clip second"), while inner rectangular clips apply
            // inside the filter RTT via per-instance `clip_rect` (unless the
            // group also has an inner alpha mask, whose pool RTT handles
            // clipping via hardware scissor).
            let phys_clip = if let Some(fl) = filter.as_ref() {
                if fl.has_inner_alpha_mask || group.clip_rect == fl.ancestor_clip {
                    NO_CLIP
                } else {
                    physical_clip(group.clip_rect, scale)
                }
            } else if group.alpha_mask.is_some() || group.isolated_layer.is_some() {
                NO_CLIP
            } else {
                physical_clip(group.clip_rect, scale)
            };
            for inst in &mut instances {
                inst.clip_rect = phys_clip;
            }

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
                (!lifted.is_empty()).then(|| (lifted, phases.overlays.layer_index(), false));
            let pieces = std::iter::once((instances, group.overlay_index, group.shared_element))
                .chain(lifted_piece);

            for (instances, overlay_index, shared_element) in pieces {
                // Split groups straddling a z-band cut so text and scroll
                // containers interleave between bands (including rounded
                // alpha-masked clips such as artboard frames); filter and
                // isolated layers must still composite atomically.
                let cuts = phases.phase_cuts.for_group(
                    overlay_index,
                    group.screen_layer,
                    shared_element,
                    group.scroll_container_key.as_deref(),
                );
                let straddles_cut = group_straddles_z_band(
                    cuts,
                    group.filter.is_some(),
                    group.isolated_layer.is_some(),
                    &instances,
                );

                if straddles_cut {
                    let mut buckets: BTreeMap<u32, Vec<QuadInstance>> = BTreeMap::new();
                    for inst in instances {
                        buckets
                            .entry(crate::compositor::z_band::band_of(cuts, inst.position[2]))
                            .or_default()
                            .push(inst);
                    }
                    for (_band, band_instances) in buckets {
                        converted_groups.push(ConvertedGroup {
                            clip_rect: group.clip_rect,
                            clip_shapes: group.clip_shapes.clone(),
                            alpha_mask: group.alpha_mask.clone(),
                            overlay_index,
                            screen_layer: group.screen_layer,
                            shared_element,
                            instances: band_instances,
                            scroll_container_key: group.scroll_container_key.clone(),
                            filter: filter.clone(),
                            isolated_layer: group.isolated_layer.clone(),
                        });
                    }
                } else {
                    converted_groups.push(ConvertedGroup {
                        clip_rect: group.clip_rect,
                        clip_shapes: group.clip_shapes.clone(),
                        alpha_mask: group.alpha_mask.clone(),
                        overlay_index,
                        screen_layer: group.screen_layer,
                        shared_element,
                        instances,
                        scroll_container_key: group.scroll_container_key.clone(),
                        filter: filter.clone(),
                        isolated_layer: group.isolated_layer.clone(),
                    });
                }
            }
        }

        // Build clip shape quads and convert them too (so materials/polygons are
        // registered). Walk `converted_groups`, not `groups`: the range-building
        // loop consumes these instances with a per-group cursor, and a z-band
        // split duplicates its group's clip shapes — one stencil write per piece.
        let mut clip_shape_instances: Vec<QuadInstance> = Vec::new();
        if phases.needs_stencil {
            for cg in &converted_groups {
                for region in &cg.clip_shapes {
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
                    clip_shape_instances.extend(self.convert_quads(&[clip_quad]));
                }
            }
        }

        ConvertedClippedGroups {
            converted_groups,
            clip_shape_instances,
            fitted_screens,
            screen_rtt_geometry,
            fitted_scroll_infos,
            single_use_scroll,
            scroll_coverage_geometry,
        }
    }

    fn sync_clipped_tables_and_stencil(
        &mut self,
        needs_stencil: bool,
    ) -> Result<(), CompositorError> {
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
            // Sync materials, gradients, and polygons (style sync waits until
            // quad upload populates the style buffer).
            resources.sync_tables(device, queue, false)?;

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

                let (phys_w, phys_h) = self.state.physical_size;
                let needs_recreate = match &resources.clip_stencil_buffer {
                    Some(ds) => ds.width != phys_w || ds.height != phys_h,
                    None => true,
                };
                if needs_recreate
                    && let Ok(buf) = DepthStencilBuffer::new(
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
        Ok(())
    }

    fn accumulate_clipped_group_ranges(
        &mut self,
        converted_groups: Vec<ConvertedGroup>,
        clip_shape_instances: &[QuadInstance],
        scroll_containers: &[ScrollContainerInfo],
        phase_cuts: &PhaseCuts,
        scale: f32,
        needs_scaling: bool,
    ) -> Result<(Vec<ClippedGroupRange>, HashSet<String>, f32), CompositorError> {
        // Compute global max_z across quads and queued text so text sitting
        // above every quad stays within the depth range instead of clipping.
        let max_z = converted_groups
            .iter()
            .flat_map(|cg| cg.instances.iter().map(|q| q.position[2]))
            .fold(1.0_f32, |acc, z| acc.max(z));
        #[cfg(feature = "text")]
        let max_z = self
            .state
            .queued_text
            .iter()
            .map(|t| t.z_index)
            .fold(max_z, f32::max);

        self.state.current_max_z = Some(max_z);
        self.state.scaled_quad_buffer.clear();

        let mut group_ranges: Vec<ClippedGroupRange> = Vec::with_capacity(converted_groups.len());
        let mut clip_shape_offset = 0usize;

        for cg in converted_groups {
            // Filtered and isolated groups can carry text only (e.g. a
            // standalone blurred label or text-only hero) and still need a range.
            if cg.instances.is_empty() && cg.filter.is_none() && cg.isolated_layer.is_none() {
                clip_shape_offset += cg.clip_shapes.len();
                continue;
            }

            let stencil_start = self.state.scaled_quad_buffer.len() as u32;
            let has_stencil = !cg.clip_shapes.is_empty();

            let stencil_count = if has_stencil {
                for _ in cg.clip_shapes {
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

            let group_start = self.state.scaled_quad_buffer.len() as u32;
            let resources_ref = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            let material = |id| resources_ref.materials.get(id);
            let drawn = with_fallbacks(
                &cg.instances,
                material,
                self.state.backdrop_config,
                self.state.preferences,
            );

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

            let raw_min_z = cg
                .instances
                .iter()
                .map(|q| q.position[2])
                .fold(f32::INFINITY, f32::min);
            let min_z = if raw_min_z.is_finite() {
                raw_min_z
            } else {
                f32::NEG_INFINITY
            };
            let z_band = {
                let cuts = phase_cuts.for_group(
                    cg.overlay_index,
                    cg.screen_layer,
                    cg.shared_element,
                    cg.scroll_container_key.as_deref(),
                );
                if !cuts.is_empty() && raw_min_z.is_finite() {
                    crate::compositor::z_band::band_of(cuts, raw_min_z)
                } else {
                    0
                }
            };

            group_ranges.push(ClippedGroupRange {
                clip_rect: cg.clip_rect,
                has_stencil,
                has_alpha_mask: cg.alpha_mask.is_some(),
                alpha_mask: cg.alpha_mask,
                filter: cg.filter,
                stencil_start,
                stencil_count,
                strata,
                overlay_index: cg.overlay_index,
                screen_layer: cg.screen_layer,
                shared_element: cg.shared_element,
                isolated_layer: cg.isolated_layer,
                scroll_container_key: cg.scroll_container_key,
                z_band,
                min_z,
                #[cfg(feature = "text")]
                filter_text: Vec::new(),
                #[cfg(feature = "text")]
                layer_text: Vec::new(),
            });
        }

        // Scroll containers carrying backdrop blur bypass the scroll RTT and
        // render directly into `scene_view`; intersect their group/instance
        // clips with `ScrollContainerInfo::clip` before compact upload.
        let direct_scroll_keys: HashSet<String> = group_ranges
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
                if let Some(fl) = gr.filter.as_mut() {
                    fl.ancestor_clip =
                        Some(super::intersect_logical_clip(fl.ancestor_clip, sc.clip));
                }
                if !gr.has_alpha_mask && gr.filter.is_none() && gr.isolated_layer.is_none() {
                    let phys_clip = physical_clip(Some(clipped), scale);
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

        // Every layer of one isolated sum must render in the same band so the
        // accumulation buffer lives within one pass rather than degrading back
        // to source-over across bands.
        let mut band_of_sum: HashMap<u64, u32> = HashMap::new();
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

        // Every member group of one filter layer renders into the same RTT in
        // a single pass, so pin them to one z-band and disable caching across
        // the span whenever any member carries a backdrop region.
        #[derive(Hash, Eq, PartialEq)]
        struct FilterBandKey {
            id: u64,
            overlay_index: Option<usize>,
            screen_layer: Option<u8>,
            shared_element: bool,
            scroll_key: Option<String>,
        }
        let mut band_of_filter: HashMap<FilterBandKey, u32> = HashMap::new();
        for gr in &group_ranges {
            if let Some(fl) = gr.filter.as_ref() {
                let key = FilterBandKey {
                    id: fl.region.identity(),
                    overlay_index: gr.overlay_index,
                    screen_layer: gr.screen_layer,
                    shared_element: gr.shared_element,
                    scroll_key: gr.scroll_container_key.clone(),
                };
                band_of_filter
                    .entry(key)
                    .and_modify(|b| *b = (*b).min(gr.z_band))
                    .or_insert(gr.z_band);
            }
        }
        for gr in &mut group_ranges {
            if let Some(fl) = gr.filter.as_ref() {
                let key = FilterBandKey {
                    id: fl.region.identity(),
                    overlay_index: gr.overlay_index,
                    screen_layer: gr.screen_layer,
                    shared_element: gr.shared_element,
                    scroll_key: gr.scroll_container_key.clone(),
                };
                if let Some(&band) = band_of_filter.get(&key) {
                    gr.z_band = band;
                }
            }
        }
        {
            let mut i = 0;
            while i < group_ranges.len() {
                let Some(target_id) = group_ranges[i].filter.as_ref().map(|f| f.region.identity())
                else {
                    i += 1;
                    continue;
                };
                let overlay_index = group_ranges[i].overlay_index;
                let screen_layer = group_ranges[i].screen_layer;
                let shared_element = group_ranges[i].shared_element;
                let scroll_key = group_ranges[i].scroll_container_key.clone();
                let start = i;
                let mut span_has_backdrop = group_ranges[i].has_backdrop();
                i += 1;
                while i < group_ranges.len()
                    && group_ranges[i].filter.as_ref().map(|f| f.region.identity())
                        == Some(target_id)
                    && group_ranges[i].overlay_index == overlay_index
                    && group_ranges[i].screen_layer == screen_layer
                    && group_ranges[i].shared_element == shared_element
                    && group_ranges[i].scroll_container_key == scroll_key
                {
                    span_has_backdrop |= group_ranges[i].has_backdrop();
                    i += 1;
                }
                if span_has_backdrop {
                    for gr in &mut group_ranges[start..i] {
                        if let Some(fl) = gr.filter.as_mut() {
                            fl.cache_key = None;
                        }
                    }
                }
            }
        }

        Ok((group_ranges, direct_scroll_keys, max_z))
    }

    #[allow(clippy::too_many_arguments)]
    fn append_decoration_quads_and_upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        group_count: u32,
        #[cfg_attr(not(feature = "text"), allow(unused_variables))] scale: f32,
        #[cfg_attr(not(feature = "text"), allow(unused_variables))] needs_scaling: bool,
        #[cfg_attr(not(feature = "text"), allow(unused_variables))] max_z: f32,
    ) -> Result<(u32, u32, u32, u32), CompositorError> {
        let (under_quad_start, under_quad_count, edit_quad_start, edit_quad_count);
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

            let max_z = decos
                .under_text
                .iter()
                .chain(decos.over_text.iter())
                .map(|q| q.position[2])
                .fold(max_z, f32::max);
            self.state.current_max_z = Some(max_z);

            let push_decos = |quads: &[QuadInstance], buf: &mut Vec<QuadInstance>| {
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

        if !self.state.compact_instance_buffer.is_empty() {
            trace_quad_upload(&self.state.scaled_quad_buffer, group_count, "background");
            let (_count, stats, _sync) = resources.background_buffer.upload_delta(
                device,
                queue,
                &self.state.compact_instance_buffer,
            );
            self.state.delta_tracker.stats = stats;
        }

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

        Ok((
            under_quad_start,
            under_quad_count,
            edit_quad_start,
            edit_quad_count,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_clipped_backdrops(
        &mut self,
        device: &Arc<wgpu::Device>,
        queue: &Arc<wgpu::Queue>,
        group_ranges: &mut [ClippedGroupRange],
        fitted_screens: &[ScreenComposite],
        screen_rtt_geometry: &HashMap<u8, RttGeometry>,
        scroll_coverage_geometry: HashMap<String, RttGeometry>,
        direct_scroll_keys: &HashSet<String>,
        single_use_scroll: &mut HashSet<String>,
        scale: f32,
        time: f64,
        max_texture_dim: u32,
        needs_stencil: bool,
    ) -> Result<PreparedBackdrops, CompositorError> {
        // Scroll containers holding cursor- or time-reactive materials cannot
        // be reused across frames without serving a frozen snapshot.
        {
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            for gr in group_ranges.iter() {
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
        }

        // Backdrop-bearing containers stay in window space so their backdrop
        // regions sample `scene_view`.
        let scroll_rtt_geometry: HashMap<String, RttGeometry> = scroll_coverage_geometry
            .into_iter()
            .filter(|(key, _)| !direct_scroll_keys.contains(key))
            .collect();

        // Decide cached screen hits once so both the backdrop region budget
        // below and the screen render loop agree.
        let screen_snapshot_hits: HashMap<u8, Arc<ViewTreeTarget>> = fitted_screens
            .iter()
            .filter(|composite| composite.cacheable)
            .filter_map(|composite| {
                let (_, physical_size) = screen_rtt_geometry.get(&composite.layer).copied()?;
                let key = crate::compositor::screen_snapshot::SnapshotKey {
                    content: composite.content_key,
                    physical_size,
                };
                let target = self.screen_snapshots.get(composite.layer, key)?;
                Some((composite.layer, Arc::clone(target)))
            })
            .collect();
        for gr in group_ranges.iter_mut() {
            if let Some(layer) = gr.screen_layer
                && screen_snapshot_hits.contains_key(&layer)
            {
                for stratum in &mut gr.strata {
                    stratum.backdrop_regions.clear();
                }
            }
        }

        // Shift backdrop regions inside an offscreen RTT subtree from window
        // space into that subtree's target space. A filtered member group with
        // an inner alpha mask or inner stencil targets the filter layer's RTT
        // as a layer surface, so its backdrops sample that RTT.
        for gr in group_ranges.iter_mut() {
            let origin = if gr.uses_filter_rtt_as_layer(needs_stencil) {
                gr.filter
                    .as_ref()
                    .map(|f| [f.target.origin.0, f.target.origin.1])
            } else {
                gr.scroll_container_key
                    .as_deref()
                    .and_then(|k| scroll_rtt_geometry.get(k))
                    .or_else(|| {
                        gr.screen_layer
                            .and_then(|layer| screen_rtt_geometry.get(&layer))
                    })
                    .map(|(origin, _)| *origin)
            };
            if let Some([ox, oy]) = origin {
                for stratum in &mut gr.strata {
                    for region in &mut stratum.backdrop_regions {
                        region.rect[0] -= ox / scale;
                        region.rect[1] -= oy / scale;
                    }
                }
            }
        }

        // Fit pipelines and the blur pool before uniform placement is baked.
        let frame_regions: Vec<_> = group_ranges
            .iter()
            .flat_map(|gr| gr.strata.iter())
            .flat_map(|s| s.backdrop_regions.iter().cloned())
            .collect();
        if !frame_regions.is_empty() {
            self.ensure_backdrop_pipelines(device, queue, &frame_regions)?;
            if let Some(resources) = self.resources.as_mut()
                && crate::compositor::render::backdrop_subpass::prepare_pool_for_regions(
                    resources,
                    device,
                    &frame_regions,
                    self.state.backdrop_config.capture_scale,
                    self.state.physical_size,
                )?
            {
                self.state.blur_cache.clear();
            }
        }

        // Budget regions to what this frame can blur; dropped tail regions keep
        // their SDF/border/lighting and lose only the blur.
        let requested_backdrop_regions: usize = group_ranges
            .iter()
            .flat_map(|gr| gr.strata.iter())
            .map(|s| s.backdrop_regions.len())
            .sum();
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

        // Prepare all region uniforms in a single call — calling it more than
        // once per frame would overwrite earlier sub-passes' dynamic slots.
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
                let blend_space = self.blend_space();

                let uniforms: Vec<_> = group_ranges
                    .iter()
                    .flat_map(|gr| {
                        let uses_filter_rtt = gr.uses_filter_rtt_as_layer(needs_stencil);
                        let layer_geometry = if uses_filter_rtt {
                            gr.filter.as_ref().map(|f| {
                                ([f.target.origin.0, f.target.origin.1], f.target.target_dims)
                            })
                        } else {
                            gr.scroll_container_key
                                .as_deref()
                                .and_then(|k| scroll_rtt_geometry.get(k))
                                .or_else(|| {
                                    gr.screen_layer
                                        .and_then(|layer| screen_rtt_geometry.get(&layer))
                                })
                                .copied()
                        };
                        let group_source_dims = layer_geometry
                            .map(|(_, dims)| dims)
                            .unwrap_or((source_w, source_h));
                        let rtt_transform = match (&gr.filter, &gr.alpha_mask, layer_geometry) {
                            (Some(filter), Some(mask), Some((layer_origin, (layer_w, layer_h))))
                                if filter.has_inner_alpha_mask =>
                            {
                                let window =
                                    crate::compositor::render::backdrop_subpass::MaskWindow::new(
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
                                    crate::compositor::render::backdrop_subpass::RttCoordinateTransform::alpha_mask_pool(
                                        &window,
                                        max_texture_dim,
                                    )
                                    .in_layer_space(layer_origin),
                                )
                            }
                            (Some(_), _, _) if uses_filter_rtt => None,
                            (Some(filter), _, None) => Some(filter.target),
                            (Some(filter), _, Some((layer_origin, _))) => {
                                Some(filter.target.in_layer_space(layer_origin))
                            }
                            (None, Some(mask), None) => {
                                let window =
                                    crate::compositor::render::backdrop_subpass::MaskWindow::new(
                                        mask.bounds,
                                        scale,
                                        [0.0, 0.0, source_w as f32, source_h as f32],
                                    );
                                Some(
                                    crate::compositor::render::backdrop_subpass::RttCoordinateTransform::alpha_mask_pool(
                                        &window,
                                        max_texture_dim,
                                    ),
                                )
                            }
                            (None, Some(mask), Some((layer_origin, (layer_w, layer_h)))) => {
                                let window =
                                    crate::compositor::render::backdrop_subpass::MaskWindow::new(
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
                                    crate::compositor::render::backdrop_subpass::RttCoordinateTransform::alpha_mask_pool(
                                        &window,
                                        max_texture_dim,
                                    )
                                    .in_layer_space(layer_origin),
                                )
                            }
                            (None, None, _) => None,
                        };
                        gr.strata
                            .iter()
                            .flat_map(|s| s.backdrop_regions.iter())
                            .map(move |region| {
                                crate::compositor::render::backdrop_subpass::build_material_uniforms(
                                    region,
                                    scale,
                                    group_source_dims,
                                    time,
                                    rtt_transform.as_ref(),
                                    placement,
                                    blend_space,
                                )
                            })
                    })
                    .collect();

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

                let mut idx_iter = indices.into_iter();
                for stratum in group_ranges.iter_mut().flat_map(|gr| gr.strata.iter_mut()) {
                    let n = stratum.backdrop_regions.len();
                    stratum.region_indices = idx_iter.by_ref().take(n).collect();
                }
            }
        }

        // Drop any region that received no prepared uniform slot so the
        // sub-pass never sees a regions / indices length mismatch.
        for stratum in group_ranges.iter_mut().flat_map(|gr| gr.strata.iter_mut()) {
            stratum
                .backdrop_regions
                .truncate(stratum.region_indices.len());
        }

        Ok(PreparedBackdrops {
            scroll_rtt_geometry,
            screen_snapshot_hits,
        })
    }
}

/// Returns `true` when a quad group should be split across z-band `cuts`.
///
/// Filter and isolated layers composite their whole subtree atomically and
/// cannot split. Alpha-masked rounded clips (e.g. rounded cards/artboards)
/// can split cleanly because each band reapplies the same mask region.
fn group_straddles_z_band(
    cuts: &[f32],
    has_filter: bool,
    has_isolated_layer: bool,
    instances: &[QuadInstance],
) -> bool {
    if cuts.is_empty() || has_filter || has_isolated_layer {
        return false;
    }
    instances.windows(2).any(|w| {
        crate::compositor::z_band::band_of(cuts, w[0].position[2])
            != crate::compositor::z_band::band_of(cuts, w[1].position[2])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quad_at_z(z: f32) -> QuadInstance {
        let mut q = QuadInstance::default();
        q.position[2] = z;
        q
    }

    #[test]
    fn alpha_masked_group_straddling_cut_splits_across_z_bands() {
        // A rounded container (alpha_mask) with z=0 page quads and z=21/22
        // modal overlay quads around a scroll-container cut at z=0.0 must
        // split so the overlay paints in band 1 above the scroll container.
        let cuts = [0.0_f32];
        let instances = [quad_at_z(0.0), quad_at_z(21.0), quad_at_z(22.0)];
        assert!(group_straddles_z_band(&cuts, false, false, &instances));
        // Filter and isolated layers stay atomic.
        assert!(!group_straddles_z_band(&cuts, true, false, &instances));
        assert!(!group_straddles_z_band(&cuts, false, true, &instances));
    }
}
