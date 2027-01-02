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
    scroll_container_key: Option<std::sync::Arc<str>>,
    filter: Option<FilterLayer>,
    view_mask_converted: Option<ConvertedViewMask>,
    isolated_layer: Option<IsolatedLayer>,
    call_order: u32,
}

/// Converted quads and stencil clip shapes for a [`FilterRegion::view_mask`]
/// subtree prior to scaling and appending into `scaled_quad_buffer`.
struct ConvertedViewMask {
    dims: (u32, u32),
    mask_scale: f32,
    groups: Vec<ConvertedViewMaskGroup>,
    needs_stencil: bool,
    #[cfg(feature = "text")]
    text_clip_shapes: Vec<Vec<QuadInstance>>,
}

struct ConvertedViewMaskGroup {
    clip_rect: Option<[f32; 4]>,
    alpha_mask: Option<AlphaMaskRegion>,
    stencil_instances: Vec<QuadInstance>,
    quad_instances: Vec<QuadInstance>,
}

/// Converts one [`ClipRegion`] into the unit SDF quad rendered into the stencil
/// attachment during Pass 1.
fn clip_region_to_quad(region: &ClipRegion) -> Quad {
    let mut style = Style::new()
        .background(Color::WHITE)
        .with_corner_radii_px(region.corner_radii)
        .shape(region.shape.clone());
    if region.rotation.abs() > 1e-6 {
        style.rotation = region.rotation;
        style.transform_origin = [0.5, 0.5];
    }
    Quad {
        position: [region.bounds[0], region.bounds[1], 0.5],
        size: [region.bounds[2], region.bounds[3]],
        style,
        render_layer: Default::default(),
        camera: None,
    }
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

/// Decoration quad ranges (`under_text` behind glyphs, `over_text` above glyphs)
/// stored in `CompositorState::scaled_quad_buffer`.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct DecoQuadRange {
    pub under_start: u32,
    pub under_count: u32,
    pub over_start: u32,
    pub over_count: u32,
}

struct UploadedDecorationQuads {
    phase_decos: Vec<Vec<DecoQuadRange>>,
    scroll_decos: HashMap<String, Vec<DecoQuadRange>>,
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
    pub phase_decos: Vec<Vec<DecoQuadRange>>,
    pub scroll_decos: HashMap<String, Vec<DecoQuadRange>>,
    pub scroll_fidelity: HashMap<String, crate::compositor::FidelityReport>,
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
    #[cfg(feature = "text")]
    text_clip_shape_instances: Vec<(usize, Vec<QuadInstance>)>,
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
        encoder: &mut wgpu::CommandEncoder,
        groups: &[ClippedQuadGroup],
        clear_color: Option<Color>,
        time: f64,
        textures: Option<&TextureManager>,
        scroll_containers: &[ScrollContainerInfo],
        screen_composites: &[ScreenComposite],
        cursor: Option<&crate::backend::cursors::CursorPosition>,
        quiescent: bool,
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
            #[cfg(feature = "text")]
            &converted.text_clip_shape_instances,
            &converted.fitted_scroll_infos,
            &converted.single_use_scroll,
            &phases.phase_cuts,
            scale,
            needs_scaling,
            quiescent,
        )?;

        let UploadedDecorationQuads {
            phase_decos,
            scroll_decos,
        } = self.append_decoration_quads_and_upload(
            &device,
            &queue,
            encoder,
            group_ranges.len() as u32,
            &converted.fitted_scroll_infos,
            &direct_scroll_keys,
            &phases,
            scale,
            needs_scaling,
            max_z,
        )?;

        // Prepare frame uniforms (steps cursor smoothing at most once per frame timestamp).
        let frame_uniforms = self.frame_uniforms([width as f32, height as f32], time, cursor);
        let frame_bind_group = {
            let resources = self
                .resources
                .as_mut()
                .ok_or(CompositorError::NotInitialized)?;
            resources.sdf_pipeline.create_frame_bind_group_staged(
                &device,
                encoder,
                &mut resources.staging_uploader,
                &frame_uniforms,
                None,
            )
        };

        let mut scroll_fidelity: HashMap<String, crate::compositor::FidelityReport> =
            HashMap::new();
        for sc in &converted.fitted_scroll_infos {
            if sc.nested_filters > 0 {
                scroll_fidelity
                    .entry(sc.key.clone())
                    .or_default()
                    .note_dropped(crate::compositor::Dropped::NestedFilter, sc.nested_filters);
            }
        }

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
            &mut scroll_fidelity,
            scale,
            time,
            max_texture_dim,
            phases.needs_stencil,
        )?;

        // Clear values are linear-light at the API; the blend space decides
        // what the pass must write (a gamma target stores raw bytes, so dark
        // clears need encoding here).
        let wgpu_clear_color = clear_color.map(|color| {
            self.resolved_clear_color(wgpu::Color {
                r: color.linear_r() as f64,
                g: color.linear_g() as f64,
                b: color.linear_b() as f64,
                a: color.alpha() as f64,
            })
        });

        // Build the frame's text plan: partition queued text between phases,
        // accumulate glyph instances into the shared buffers, and upload them
        // once. Without the `text` feature the plan is empty and the phase
        // loops run their quad passes unchanged.
        #[cfg(feature = "text")]
        let text_plan = self.accumulate_clipped_text(
            &queue,
            encoder,
            scale,
            phases.num_screen_layers,
            phases.has_shared_phase,
            phases.overlays,
            &phases.phase_cuts,
            &direct_scroll_keys,
            scroll_containers,
            &mut group_ranges,
            &mut scroll_fidelity,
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
            phase_decos,
            scroll_decos,
            scroll_fidelity,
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
        let group_needs_stencil = groups.iter().any(|g| {
            !g.clip_shapes.is_empty()
                || g.filter
                    .as_ref()
                    .and_then(|f| f.view_mask())
                    .is_some_and(|vm| {
                        vm.quad_groups.iter().any(|mg| !mg.clip_shapes.is_empty())
                            || vm.text.iter().any(|mt| !mt.clip_shapes.is_empty())
                    })
        });
        #[cfg(feature = "text")]
        let needs_stencil = group_needs_stencil
            || self
                .state
                .text
                .queued_text
                .iter()
                .any(|t| !t.clip_shapes.is_empty());
        #[cfg(not(feature = "text"))]
        let needs_stencil = group_needs_stencil;

        // Count only groups that will actually emit a `ClippedGroupRange` —
        // a group whose quads all leave for the layer-overlay phase renders
        // nothing of its own.
        let has_layer_overlay_text = self.state.text.has_layer_overlay_text();
        let overlays = OverlayPhases {
            tree: groups
                .iter()
                .filter(|g| kept_quads(g).next().is_some() || g.filter.is_some())
                .filter_map(|g| g.overlay_index)
                .chain(self.state.text.overlay_phase_indices())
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

        let container_orders: Vec<crate::compositor::z_band::ZOrder> = scroll_containers
            .iter()
            .map(|sc| crate::compositor::z_band::ZOrder::new(sc.z, sc.call_order))
            .collect();
        #[cfg(feature = "text")]
        let phase_cuts = compute_phase_cuts(
            &self.state.text.queued_text,
            groups,
            &container_orders,
            num_screen_layers,
            has_shared_phase,
            overlays,
        );
        #[cfg(not(feature = "text"))]
        let phase_cuts = PhaseCuts {
            main: crate::compositor::z_band::compute_cuts(
                container_orders.iter().copied(),
                groups
                    .iter()
                    .filter(|g| is_main_phase_group(g))
                    .flat_map(|g| {
                        kept_quads(g).map(move |q| {
                            crate::compositor::z_band::ZOrder::new(q.position[2], g.call_order)
                        })
                    }),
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

        let bucket_scroll_dim = |n: u32| -> u32 {
            // Quantize to 256px buckets (clamped to device max) so live window
            // resizes and zoom gestures reuse existing scroll RTT textures
            // without GPU reallocation churn.
            let bucketed = n.div_ceil(256).saturating_mul(256);
            bucketed.min(max_texture_dim).max(n)
        };
        let scroll_coverage_geometry: HashMap<String, RttGeometry> = fitted_scroll_infos
            .iter()
            .map(|sc| {
                let [cx, cy, cw, ch] = sc.bounds;
                let [ml, mt, mr, mb] = sc.overscan;
                let (ex, ey) = (cx - ml, cy - mt);
                let (ew, eh) = (cw + ml + mr, ch + mt + mb);
                let ox = (ex * scale).floor();
                let oy = (ey * scale).floor();
                let tw = bucket_scroll_dim((((ex + ew) * scale).ceil() - ox).max(1.0) as u32);
                let th = bucket_scroll_dim((((ey + eh) * scale).ceil() - oy).max(1.0) as u32);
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

        let raw_instances: Vec<Vec<QuadInstance>> = groups
            .iter()
            .map(|group| {
                if group.prelowered.len() == group.quads.len() {
                    group
                        .quads
                        .iter()
                        .zip(&group.prelowered)
                        .map(|(quad, pre)| match pre {
                            Some(inst) => *inst,
                            None => quad.to_instance(self),
                        })
                        .collect()
                } else {
                    self.convert_quads(&group.quads)
                }
            })
            .collect();

        // Promote crisp RoundedRect alpha masks into single-pass clipping when
        // no two quads overlap the same corner arc and no backdrop needs the
        // offscreen mask RTT. Eliminates 3-pass alpha-mask RTTs while staying
        // mathematically identical to the offscreen mask path.
        let rounded_clip_promotions = if let Some(resources_ref) = self.resources.as_ref() {
            plan_analytical_rounded_clips(
                groups,
                &planned_filters,
                &raw_instances,
                |id| resources_ref.materials.get(id),
                |id| resources_ref.materials.outer_shadow_reach_logical(id),
                self.state.backdrop_config,
                self.state.preferences,
                scale,
            )
        } else {
            (0..groups.len())
                .map(|_| RoundedClipPromotion::KeepMask)
                .collect()
        };

        let mut converted_groups = Vec::with_capacity(groups.len());

        for (((group, filter), mut instances), promotion) in groups
            .iter()
            .zip(planned_filters)
            .zip(raw_instances)
            .zip(rounded_clip_promotions)
        {
            let (effective_clip, effective_alpha_mask) = match promotion {
                RoundedClipPromotion::KeepMask => (group.clip_rect, group.alpha_mask.clone()),
                RoundedClipPromotion::PlainRect(tightened) => (Some(tightened), None),
                RoundedClipPromotion::Analytical {
                    tightened_clip,
                    mask_bounds_phys,
                    mask_radii_phys,
                    touching_quads,
                } => {
                    for (inst, touches) in instances.iter_mut().zip(touching_quads) {
                        if touches {
                            inst.rounded_clip_rect = mask_bounds_phys;
                            inst.rounded_clip_radii = mask_radii_phys;
                        }
                    }
                    (Some(tightened_clip), None)
                }
            };

            // Alpha-mask and isolated groups clip nothing (NO_CLIP): the
            // alpha-mask RTT path applies its own scissor rects. Inside a
            // filter layer, ancestor clips wait for Pass 3 ("filter first,
            // ancestor clip second"), while inner rectangular clips apply
            // inside the filter RTT via per-instance `clip_rect` (unless the
            // group also has an inner alpha mask, whose pool RTT handles
            // clipping via hardware scissor).
            let phys_clip = if let Some(fl) = filter.as_ref() {
                if fl.has_inner_alpha_mask || effective_clip == fl.ancestor_clip {
                    NO_CLIP
                } else {
                    physical_clip(effective_clip, scale)
                }
            } else if effective_alpha_mask.is_some() || group.isolated_layer.is_some() {
                NO_CLIP
            } else {
                physical_clip(effective_clip, scale)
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
                    group.call_order,
                    &instances,
                );

                if straddles_cut {
                    let mut buckets: BTreeMap<u32, Vec<QuadInstance>> = BTreeMap::new();
                    for inst in instances {
                        buckets
                            .entry(crate::compositor::z_band::band_of(
                                cuts,
                                crate::compositor::z_band::ZOrder::new(
                                    inst.position[2],
                                    group.call_order,
                                ),
                            ))
                            .or_default()
                            .push(inst);
                    }
                    for (_band, band_instances) in buckets {
                        converted_groups.push(ConvertedGroup {
                            clip_rect: effective_clip,
                            clip_shapes: group.clip_shapes.clone(),
                            alpha_mask: effective_alpha_mask.clone(),
                            overlay_index,
                            screen_layer: group.screen_layer,
                            shared_element,
                            instances: band_instances,
                            scroll_container_key: group.scroll_container_key.clone(),
                            filter: filter.clone(),
                            view_mask_converted: None,
                            isolated_layer: group.isolated_layer.clone(),
                            call_order: group.call_order,
                        });
                    }
                } else {
                    converted_groups.push(ConvertedGroup {
                        clip_rect: effective_clip,
                        clip_shapes: group.clip_shapes.clone(),
                        alpha_mask: effective_alpha_mask.clone(),
                        overlay_index,
                        screen_layer: group.screen_layer,
                        shared_element,
                        instances,
                        scroll_container_key: group.scroll_container_key.clone(),
                        filter: filter.clone(),
                        view_mask_converted: None,
                        isolated_layer: group.isolated_layer.clone(),
                        call_order: group.call_order,
                    });
                }
            }
        }

        // Re-check any remaining `KeepMask` rounded-rect groups after
        // `RenderLayer::Overlay` lifting and z-band splitting: pieces that
        // landed in their own `(phase, z_band)` never coalesce with other bands
        // anyway, so a piece with <= 1 corner-touching quad per corner and no
        // backdrop promotes cleanly to `PlainRect` or `Analytical` with
        // bit-identical output and zero RTT passes.
        if let Some(resources_ref) = self.resources.as_ref() {
            promote_post_split_rounded_masks(
                &mut converted_groups,
                &phases.phase_cuts,
                |id| resources_ref.materials.get(id),
                |id| resources_ref.materials.outer_shadow_reach_logical(id),
                self.state.backdrop_config,
                self.state.preferences,
                scale,
            );
        }

        // Build clip shape quads and convert them too (so materials/polygons are
        // registered). Walk `converted_groups`, not `groups`: the range-building
        // loop consumes these instances with a per-group cursor, and a z-band
        // split duplicates its group's clip shapes — one stencil write per piece.
        let max_stencil_depth = usize::from(crate::api::MAX_STENCIL_MASK_DEPTH);
        let mut clip_shape_instances: Vec<QuadInstance> = Vec::new();
        if phases.needs_stencil {
            for cg in &mut converted_groups {
                if cg.clip_shapes.len() > max_stencil_depth {
                    let dropped = cg.clip_shapes.len() - max_stencil_depth;
                    self.state
                        .fidelity
                        .note_dropped(crate::compositor::Dropped::StencilMaskDepth, dropped);
                    cg.clip_shapes.truncate(max_stencil_depth);
                }
                for region in &cg.clip_shapes {
                    clip_shape_instances.extend(self.convert_quads(&[clip_region_to_quad(region)]));
                }
            }
        }

        // Convert clip shapes carried by queued text items before `sync_tables`
        // so any custom polygons/paths inside a text clip shape are registered.
        #[cfg(feature = "text")]
        let mut text_clip_shape_instances: Vec<(usize, Vec<QuadInstance>)> = Vec::new();
        #[cfg(feature = "text")]
        if phases.needs_stencil {
            let text_clips: Vec<(usize, Vec<ClipRegion>)> = self
                .state
                .text
                .queued_text
                .iter()
                .enumerate()
                .filter(|(_, t)| !t.clip_shapes.is_empty())
                .map(|(i, t)| (i, t.clip_shapes.clone()))
                .collect();
            for (idx, mut shapes) in text_clips {
                if shapes.len() > max_stencil_depth {
                    let dropped = shapes.len() - max_stencil_depth;
                    self.state
                        .fidelity
                        .note_dropped(crate::compositor::Dropped::StencilMaskDepth, dropped);
                    shapes.truncate(max_stencil_depth);
                }
                let mut converted_shapes = Vec::with_capacity(shapes.len());
                for region in &shapes {
                    converted_shapes.extend(self.convert_quads(&[clip_region_to_quad(region)]));
                }
                if !converted_shapes.is_empty() {
                    text_clip_shape_instances.push((idx, converted_shapes));
                }
            }
        }

        // Convert `View::mask` subtrees once per unique filter layer span head,
        // before `sync_tables` so all mask materials, gradients, and polygons
        // are uploaded cleanly in the frame's single table sync.
        let mut seen_view_mask_spans: HashSet<(u64, Option<u8>, Option<Arc<str>>)> = HashSet::new();
        for cg in &mut converted_groups {
            let Some(filter_layer) = cg.filter.as_ref() else {
                continue;
            };
            let Some(vm) = filter_layer.region.view_mask() else {
                continue;
            };
            let span_key = (
                filter_layer.region.identity(),
                cg.screen_layer,
                cg.scroll_container_key.clone(),
            );
            if !seen_view_mask_spans.insert(span_key) {
                continue;
            }
            let vm = vm.clone();
            let [_, _, ew, eh] = filter_layer.region.element;
            let raw_w = (ew * scale).ceil().max(1.0);
            let raw_h = (eh * scale).ceil().max(1.0);
            let max_dim_f = max_texture_dim as f32;
            let (mask_w, mask_h, mask_scale) = if raw_w > max_dim_f || raw_h > max_dim_f {
                self.state
                    .fidelity
                    .note_degraded(crate::compositor::Degraded::Resolution, 1);
                let shrink = (max_dim_f / raw_w).min(max_dim_f / raw_h);
                (
                    (raw_w * shrink).floor().max(1.0) as u32,
                    (raw_h * shrink).floor().max(1.0) as u32,
                    scale * shrink,
                )
            } else {
                (raw_w as u32, raw_h as u32, scale)
            };

            let mut mask_groups = Vec::with_capacity(vm.quad_groups.len());
            let mut mask_needs_stencil = false;
            for mg in &vm.quad_groups {
                if mg.quads.is_empty() {
                    continue;
                }
                let mut quad_instances = self.convert_quads(&mg.quads);
                let phys_clip = if mg.alpha_mask.is_some() {
                    NO_CLIP
                } else {
                    physical_clip(mg.clip_rect, mask_scale)
                };
                for inst in &mut quad_instances {
                    inst.clip_rect = phys_clip;
                }
                let shape_count = mg.clip_shapes.len().min(max_stencil_depth);
                if mg.clip_shapes.len() > max_stencil_depth {
                    self.state.fidelity.note_dropped(
                        crate::compositor::Dropped::StencilMaskDepth,
                        mg.clip_shapes.len() - max_stencil_depth,
                    );
                }
                let mut stencil_instances = Vec::with_capacity(shape_count);
                for region in mg.clip_shapes.iter().take(shape_count) {
                    stencil_instances.extend(self.convert_quads(&[clip_region_to_quad(region)]));
                }
                if !stencil_instances.is_empty() {
                    mask_needs_stencil = true;
                }
                mask_groups.push(ConvertedViewMaskGroup {
                    clip_rect: mg.clip_rect,
                    alpha_mask: mg.alpha_mask.clone(),
                    stencil_instances,
                    quad_instances,
                });
            }

            #[cfg(feature = "text")]
            let mut text_clip_shapes = Vec::with_capacity(vm.text.len());
            #[cfg(feature = "text")]
            for mt in &vm.text {
                let shape_count = mt.clip_shapes.len().min(max_stencil_depth);
                let mut converted_shapes = Vec::with_capacity(shape_count);
                for region in mt.clip_shapes.iter().take(shape_count) {
                    converted_shapes.extend(self.convert_quads(&[clip_region_to_quad(region)]));
                }
                if !converted_shapes.is_empty() {
                    mask_needs_stencil = true;
                }
                text_clip_shapes.push(converted_shapes);
            }

            cg.view_mask_converted = Some(ConvertedViewMask {
                dims: (mask_w, mask_h),
                mask_scale,
                groups: mask_groups,
                needs_stencil: mask_needs_stencil,
                #[cfg(feature = "text")]
                text_clip_shapes,
            });
        }

        ConvertedClippedGroups {
            converted_groups,
            clip_shape_instances,
            #[cfg(feature = "text")]
            text_clip_shape_instances,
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
                            .create_stencil_increment_variant(device),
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
        if needs_stencil {
            self.note_clip_stencil_used();
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn accumulate_clipped_group_ranges(
        &mut self,
        converted_groups: Vec<ConvertedGroup>,
        clip_shape_instances: &[QuadInstance],
        #[cfg(feature = "text")] text_clip_shape_instances: &[(usize, Vec<QuadInstance>)],
        scroll_containers: &[ScrollContainerInfo],
        single_use_scroll: &HashSet<String>,
        phase_cuts: &PhaseCuts,
        scale: f32,
        needs_scaling: bool,
        quiescent: bool,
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
            .text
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
            #[cfg(feature = "text")]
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
                    crate::compositor::z_band::band_of(
                        cuts,
                        crate::compositor::z_band::ZOrder::new(raw_min_z, cg.call_order),
                    )
                } else {
                    0
                }
            };

            let mut filter = cg.filter;
            if let (Some(cvm), Some(fl)) = (cg.view_mask_converted, filter.as_mut()) {
                let m_scale = cvm.mask_scale;
                let m_needs_scaling = (m_scale - 1.0).abs() >= 0.001;
                let mut prepared_groups = Vec::with_capacity(cvm.groups.len());
                for mg in cvm.groups {
                    let m_stencil_start = self.state.scaled_quad_buffer.len() as u32;
                    for q in &mg.stencil_instances {
                        let mut scaled = if m_needs_scaling {
                            q.scaled(m_scale)
                        } else {
                            *q
                        };
                        scaled.position[2] = 0.5;
                        self.state.scaled_quad_buffer.push(scaled);
                    }
                    let m_stencil_count =
                        self.state.scaled_quad_buffer.len() as u32 - m_stencil_start;

                    let m_content_start = self.state.scaled_quad_buffer.len() as u32;
                    for q in &mg.quad_instances {
                        let mut scaled = if m_needs_scaling {
                            q.scaled(m_scale)
                        } else {
                            *q
                        };
                        scaled.position[2] = if max_z > 0.0 {
                            (q.position[2] / max_z) * 0.999 + 0.0005
                        } else {
                            0.5
                        };
                        self.state.scaled_quad_buffer.push(scaled);
                    }
                    let m_content_count =
                        self.state.scaled_quad_buffer.len() as u32 - m_content_start;
                    prepared_groups.push(PreparedViewMaskGroup {
                        clip_rect: mg.clip_rect,
                        alpha_mask: mg.alpha_mask,
                        stencil_start: m_stencil_start,
                        stencil_count: m_stencil_count,
                        content_start: m_content_start,
                        content_count: m_content_count,
                    });
                }

                #[cfg(feature = "text")]
                let mut text_stencil_ranges = Vec::with_capacity(cvm.text_clip_shapes.len());
                #[cfg(feature = "text")]
                for shapes in &cvm.text_clip_shapes {
                    if shapes.is_empty() {
                        text_stencil_ranges.push(None);
                    } else {
                        let s_start = self.state.scaled_quad_buffer.len() as u32;
                        for q in shapes {
                            let mut scaled = if m_needs_scaling {
                                q.scaled(m_scale)
                            } else {
                                *q
                            };
                            scaled.position[2] = 0.5;
                            self.state.scaled_quad_buffer.push(scaled);
                        }
                        let s_count = self.state.scaled_quad_buffer.len() as u32 - s_start;
                        text_stencil_ranges.push(Some((s_start, s_count)));
                    }
                }

                fl.prepared_view_mask = Some(Box::new(PreparedViewMask {
                    dims: cvm.dims,
                    mask_scale: m_scale,
                    groups: prepared_groups,
                    needs_stencil: cvm.needs_stencil,
                    #[cfg(feature = "text")]
                    text_stencil_ranges,
                    #[cfg(feature = "text")]
                    text_runs: Vec::new(),
                }));
            }

            group_ranges.push(ClippedGroupRange {
                clip_rect: cg.clip_rect,
                has_stencil,
                has_alpha_mask: cg.alpha_mask.is_some(),
                alpha_mask: cg.alpha_mask,
                filter,
                stencil_start,
                stencil_count,
                strata,
                overlay_index: cg.overlay_index,
                screen_layer: cg.screen_layer,
                shared_element: cg.shared_element,
                isolated_layer: cg.isolated_layer,
                scroll_container_key: cg.scroll_container_key,
                z_band,
                #[cfg(feature = "text")]
                min_z,
                #[cfg(feature = "text")]
                filter_text: Vec::new(),
                #[cfg(feature = "text")]
                layer_text: Vec::new(),
            });
        }

        // Append stencil clip shapes for queued text runs into the same
        // `scaled_quad_buffer` before upload, stamping each `QueuedText` with
        // its `(stencil_start, stencil_count)` range.
        #[cfg(feature = "text")]
        for (text_idx, shapes) in text_clip_shape_instances {
            let s_start = self.state.scaled_quad_buffer.len() as u32;
            for q in shapes {
                let mut scaled = if needs_scaling { q.scaled(scale) } else { *q };
                scaled.position[2] = 0.5;
                self.state.scaled_quad_buffer.push(scaled);
            }
            let s_count = self.state.scaled_quad_buffer.len() as u32 - s_start;
            if s_count > 0
                && let Some(qt) = self.state.text.queued_text.get_mut(*text_idx)
            {
                qt.prepared_stencil_range = Some((s_start, s_count));
            }
        }

        // Scroll containers carrying backdrop blur, or non-quiescent / single-use
        // containers whose RTT would never validate on the next frame, bypass the
        // overscanned scroll RTT and render directly into `scene_view`. Intersect
        // their group/instance clips with `ScrollContainerInfo::clip` before
        // compact upload.
        let mut direct_scroll_keys: HashSet<String> = group_ranges
            .iter()
            .filter(|gr| gr.has_backdrop())
            .filter_map(|gr| gr.scroll_container_key.as_deref().map(str::to_owned))
            .collect();
        for sc in scroll_containers {
            if !self
                .content_layer_cache
                .is_frame_quiescent(&sc.key, quiescent)
                || single_use_scroll.contains(sc.key.as_str())
            {
                direct_scroll_keys.insert(sc.key.clone());
            }
        }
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
                if gr.alpha_mask.is_none()
                    && let Some((bounds, corner_radii)) = sc.clip_rounded_rect
                {
                    gr.alpha_mask = Some(crate::layout::AlphaMaskRegion {
                        shape: crate::api::Shape::RoundedRect,
                        bounds,
                        corner_radii,
                        feather: 0.0,
                    });
                    gr.has_alpha_mask = true;
                }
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
            scroll_key: Option<std::sync::Arc<str>>,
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
        encoder: &mut wgpu::CommandEncoder,
        group_count: u32,
        #[cfg_attr(not(feature = "text"), allow(unused_variables))]
        scroll_containers: &[ScrollContainerInfo],
        #[cfg_attr(not(feature = "text"), allow(unused_variables))] direct_scroll_keys: &HashSet<
            String,
        >,
        #[cfg_attr(not(feature = "text"), allow(unused_variables))] phases: &ClippedPhaseSummary,
        #[cfg_attr(not(feature = "text"), allow(unused_variables))] scale: f32,
        #[cfg_attr(not(feature = "text"), allow(unused_variables))] needs_scaling: bool,
        #[cfg_attr(not(feature = "text"), allow(unused_variables))] max_z: f32,
    ) -> Result<UploadedDecorationQuads, CompositorError> {
        #[cfg_attr(not(feature = "text"), allow(unused_mut))]
        let mut phase_decos: Vec<Vec<DecoQuadRange>> = Vec::new();
        #[cfg_attr(not(feature = "text"), allow(unused_mut))]
        let mut scroll_decos: HashMap<String, Vec<DecoQuadRange>> = HashMap::new();
        #[cfg(feature = "text")]
        {
            use crate::compositor::layer_overlay::is_layer_overlay_text;
            use crate::compositor::render::text_helpers::{
                TextDecorationQuads, collect_item_text_decorations,
            };

            let text_items = std::mem::take(&mut self.state.text.queued_text);
            let resources = self
                .resources
                .as_mut()
                .ok_or(CompositorError::NotInitialized)?;

            // The records of the edited text a frame shows start empty each frame.
            self.state.text.clear_edit_records();
            #[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
            self.state.edit_text_layouts.clear();

            let num_phases =
                1 + phases.num_screen_layers + phases.num_shared_phases + phases.overlays.count();
            let mut phase_buckets: Vec<Vec<TextDecorationQuads>> = Vec::with_capacity(num_phases);
            phase_buckets.push(
                (0..=phases.phase_cuts.main.len())
                    .map(|_| TextDecorationQuads::default())
                    .collect(),
            );
            for layer in 0..phases.num_screen_layers {
                let cuts = phases
                    .phase_cuts
                    .screen
                    .get(layer)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                phase_buckets.push(
                    (0..=cuts.len())
                        .map(|_| TextDecorationQuads::default())
                        .collect(),
                );
            }
            if phases.has_shared_phase {
                phase_buckets.push(
                    (0..=phases.phase_cuts.shared.len())
                        .map(|_| TextDecorationQuads::default())
                        .collect(),
                );
            }
            for overlay_idx in 0..phases.overlays.count() {
                let cuts = phases
                    .phase_cuts
                    .overlay
                    .get(overlay_idx)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                phase_buckets.push(
                    (0..=cuts.len())
                        .map(|_| TextDecorationQuads::default())
                        .collect(),
                );
            }

            let mut scroll_buckets: HashMap<String, Vec<TextDecorationQuads>> = HashMap::new();

            if let Some(text_renderer) = resources.text.text_renderer.as_mut() {
                for text in &text_items {
                    let order =
                        crate::compositor::z_band::ZOrder::new(text.z_index, text.call_order);

                    // Route each text item's decorations to the exact same phase
                    // and z-band as `accumulate_clipped_text` so carets,
                    // selections, underlines, and span backgrounds render with
                    // their own overlay/screen/shared/main/scroll pass instead
                    // of being buried behind modals or transition screens.
                    if is_layer_overlay_text(text)
                        && let Some(ov_idx) = phases.overlays.layer_index()
                    {
                        let phase =
                            1 + phases.num_screen_layers + phases.num_shared_phases + ov_idx;
                        let cuts = phases
                            .phase_cuts
                            .overlay
                            .get(ov_idx)
                            .map(Vec::as_slice)
                            .unwrap_or(&[]);
                        let band = crate::compositor::z_band::band_of(cuts, order) as usize;
                        if let Some(bucket) = phase_buckets
                            .get_mut(phase)
                            .and_then(|bands| bands.get_mut(band))
                        {
                            collect_item_text_decorations(
                                &mut self.state,
                                text_renderer,
                                text,
                                text.clip_bounds,
                                scale,
                                true,
                                bucket,
                            );
                        }
                    } else if is_main_phase_text(text, phases.has_shared_phase) {
                        let band =
                            crate::compositor::z_band::band_of(&phases.phase_cuts.main, order)
                                as usize;
                        if let Some(bucket) = phase_buckets
                            .get_mut(0)
                            .and_then(|bands| bands.get_mut(band))
                        {
                            collect_item_text_decorations(
                                &mut self.state,
                                text_renderer,
                                text,
                                text.clip_bounds,
                                scale,
                                true,
                                bucket,
                            );
                        }
                    } else if let Some(ov_idx) = text.overlay_index
                        && ov_idx < phases.overlays.count()
                    {
                        let phase =
                            1 + phases.num_screen_layers + phases.num_shared_phases + ov_idx;
                        let cuts = phases
                            .phase_cuts
                            .overlay
                            .get(ov_idx)
                            .map(Vec::as_slice)
                            .unwrap_or(&[]);
                        let band = crate::compositor::z_band::band_of(cuts, order) as usize;
                        if let Some(bucket) = phase_buckets
                            .get_mut(phase)
                            .and_then(|bands| bands.get_mut(band))
                        {
                            collect_item_text_decorations(
                                &mut self.state,
                                text_renderer,
                                text,
                                text.clip_bounds,
                                scale,
                                true,
                                bucket,
                            );
                        }
                    } else if phases.num_screen_layers > 0 && is_screen_transition_text(text) {
                        let layer = text.screen_layer.unwrap_or(0) as usize;
                        let phase = 1 + layer;
                        let cuts = phases
                            .phase_cuts
                            .screen
                            .get(layer)
                            .map(Vec::as_slice)
                            .unwrap_or(&[]);
                        let band = crate::compositor::z_band::band_of(cuts, order) as usize;
                        if let Some(bucket) = phase_buckets
                            .get_mut(phase)
                            .and_then(|bands| bands.get_mut(band))
                        {
                            collect_item_text_decorations(
                                &mut self.state,
                                text_renderer,
                                text,
                                text.clip_bounds,
                                scale,
                                true,
                                bucket,
                            );
                        }
                    } else if phases.has_shared_phase && in_shared_element_band(text.z_index, true)
                    {
                        let phase = 1 + phases.num_screen_layers;
                        let band =
                            crate::compositor::z_band::band_of(&phases.phase_cuts.shared, order)
                                as usize;
                        if let Some(bucket) = phase_buckets
                            .get_mut(phase)
                            .and_then(|bands| bands.get_mut(band))
                        {
                            collect_item_text_decorations(
                                &mut self.state,
                                text_renderer,
                                text,
                                text.clip_bounds,
                                scale,
                                true,
                                bucket,
                            );
                        }
                    } else if let Some(ref scroll_key) = text.scroll_container_key {
                        let clip_bounds = if direct_scroll_keys.contains(scroll_key.as_ref())
                            && let Some(sc) = scroll_containers
                                .iter()
                                .find(|sc| sc.key == scroll_key.as_ref())
                        {
                            Some(super::intersect_logical_clip(text.clip_bounds, sc.clip))
                        } else {
                            text.clip_bounds
                        };
                        let cuts = phases
                            .phase_cuts
                            .scroll
                            .get(scroll_key.as_ref())
                            .map(Vec::as_slice)
                            .unwrap_or(&[]);
                        let band = crate::compositor::z_band::band_of(cuts, order) as usize;
                        let bands = scroll_buckets
                            .entry(scroll_key.as_ref().to_owned())
                            .or_insert_with(|| {
                                (0..=cuts.len())
                                    .map(|_| TextDecorationQuads::default())
                                    .collect()
                            });
                        if band >= bands.len() {
                            bands.resize_with(band + 1, TextDecorationQuads::default);
                        }
                        collect_item_text_decorations(
                            &mut self.state,
                            text_renderer,
                            text,
                            clip_bounds,
                            scale,
                            true,
                            &mut bands[band],
                        );
                    } else {
                        let band =
                            crate::compositor::z_band::band_of(&phases.phase_cuts.main, order)
                                as usize;
                        if let Some(bucket) = phase_buckets
                            .get_mut(0)
                            .and_then(|bands| bands.get_mut(band))
                        {
                            collect_item_text_decorations(
                                &mut self.state,
                                text_renderer,
                                text,
                                text.clip_bounds,
                                scale,
                                true,
                                bucket,
                            );
                        }
                    }
                }
            }
            self.state.text.queued_text = text_items;

            let max_z = phase_buckets
                .iter()
                .flat_map(|bands| bands.iter())
                .chain(scroll_buckets.values().flat_map(|bands| bands.iter()))
                .flat_map(|b| b.under_text.iter().chain(b.over_text.iter()))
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

            phase_decos.reserve(phase_buckets.len());
            for bands in phase_buckets {
                let mut ranges = Vec::with_capacity(bands.len());
                for band in &bands {
                    let (under_start, under_count) =
                        push_decos(&band.under_text, &mut self.state.scaled_quad_buffer);
                    let (over_start, over_count) =
                        push_decos(&band.over_text, &mut self.state.scaled_quad_buffer);
                    ranges.push(DecoQuadRange {
                        under_start,
                        under_count,
                        over_start,
                        over_count,
                    });
                }
                phase_decos.push(ranges);
            }

            for (key, bands) in scroll_buckets {
                let mut ranges = Vec::with_capacity(bands.len());
                let mut any = false;
                for band in &bands {
                    let (under_start, under_count) =
                        push_decos(&band.under_text, &mut self.state.scaled_quad_buffer);
                    let (over_start, over_count) =
                        push_decos(&band.over_text, &mut self.state.scaled_quad_buffer);
                    if under_count > 0 || over_count > 0 {
                        any = true;
                    }
                    ranges.push(DecoQuadRange {
                        under_start,
                        under_count,
                        over_start,
                        over_count,
                    });
                }
                if any {
                    scroll_decos.insert(key, ranges);
                }
            }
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
            let (_count, stats, _sync) = resources.background_buffer.upload_delta_staged(
                device,
                queue,
                encoder,
                &mut resources.staging_uploader,
                &self.state.compact_instance_buffer,
            );
            self.state.delta_tracker.stats = stats;
        }

        let style_sync = resources
            .styles
            .sync_staged(device, queue, encoder, &mut resources.staging_uploader)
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
                    resources.polygons.vertices_gpu_buffer(),
                    resources.styles.gpu_buffer(),
                    resources.materials.shadow_gpu_buffer(),
                );
        }

        Ok(UploadedDecorationQuads {
            phase_decos,
            scroll_decos,
        })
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
        scroll_fidelity: &mut HashMap<String, crate::compositor::FidelityReport>,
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
                        if let Some(ref mut plane) = region.transform_3d {
                            *plane = plane.shifted_xy(-ox / scale, -oy / scale);
                        }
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
            let format = self
                .state
                .surface_format
                .ok_or(CompositorError::NotInitialized)?;
            let max_regions = self.state.max_backdrop_regions;
            self.note_blur_pool_used();
            if let Some(resources) = self.resources.as_mut()
                && crate::compositor::render::backdrop_subpass::prepare_pool_for_regions(
                    resources,
                    device,
                    &frame_regions,
                    self.state.backdrop_config.effective_capture_scale(),
                    self.state.physical_size,
                    max_regions,
                    format,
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

                let (uniforms, planes_3d): (Vec<_>, Vec<_>) = group_ranges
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
                                crate::compositor::render::backdrop_subpass::build_material_uniforms_and_plane(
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
                    .unzip();

                let indices = material_pipeline
                    .prepare_region_uniforms_with_planes(queue, &uniforms, &planes_3d)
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
                        for gr in group_ranges.iter() {
                            if let Some(key) = gr.scroll_container_key.as_deref() {
                                let count: usize =
                                    gr.strata.iter().map(|s| s.backdrop_regions.len()).sum();
                                if count > 0 {
                                    scroll_fidelity
                                        .entry(key.to_owned())
                                        .or_default()
                                        .note_dropped(
                                            crate::compositor::Dropped::BackdropBlur,
                                            count,
                                        );
                                }
                            }
                        }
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

/// Outcome of exact rounded-clip classification for a [`ClippedQuadGroup`].
#[derive(Debug, PartialEq)]
enum RoundedClipPromotion {
    /// Keep the group's existing `alpha_mask` (RTT path or no mask).
    KeepMask,
    /// No quad in the mask cluster reaches any corner arc: rectangular clip is bit-exact.
    PlainRect([f32; 4]),
    /// Every corner arc is touched by at most one quad: single-pass analytical clip is exact.
    Analytical {
        tightened_clip: [f32; 4],
        mask_bounds_phys: [f32; 4],
        mask_radii_phys: [f32; 4],
        touching_quads: Vec<bool>,
    },
}

/// CSS Backgrounds & Borders §5.5 corner-radius normalization (mirrors `sdf.wgsl`).
pub(super) fn normalize_rounded_clip_radii(radii: [f32; 4], size: [f32; 2]) -> [f32; 4] {
    let r = radii.map(|v| v.max(0.0));
    let sums = [r[0] + r[1], r[3] + r[2], r[0] + r[3], r[1] + r[2]];
    let edges = [size[0], size[0], size[1], size[1]];
    let mut factor = 1.0_f32;
    for i in 0..4 {
        factor = factor.min(edges[i] / sums[i].max(1e-6));
    }
    r.map(|v| v * factor)
}

/// Intersects an optional clip rect with `mask_bounds`, clamping collapsed dims to 0.
fn intersect_mask_clip(clip_rect: Option<[f32; 4]>, mask_bounds: [f32; 4]) -> [f32; 4] {
    let Some([cx, cy, cw, ch]) = clip_rect else {
        return mask_bounds;
    };
    let [mx, my, mw, mh] = mask_bounds;
    let x0 = cx.max(mx);
    let y0 = cy.max(my);
    let x1 = (cx + cw).min(mx + mw);
    let y1 = (cy + ch).min(my + mh);
    [x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0)]
}

/// Conservative logical-pixel AABB `[min_x, min_y, max_x, max_y]` of a quad's
/// painted extent (including outer shadows, outlines, AA margin, and transforms).
/// Returns `None` for degenerate/invisible quads or perspective-projected quads
/// (which the caller treats conservatively as touching all corners).
pub(super) fn quad_conservative_logical_aabb(
    inst: &QuadInstance,
    outer_shadow_reach: f32,
    skew_x: f32,
    skew_y: f32,
) -> Option<[f32; 4]> {
    if inst.opacity <= 0.0 || (inst.size[0] <= 0.0 && inst.size[1] <= 0.0) {
        return None;
    }
    if inst.perspective_distance > 0.0 {
        return Some([
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
            f32::INFINITY,
            f32::INFINITY,
        ]);
    }
    let outline_reach = if inst.is_outline_only() {
        inst.outline_offset + inst.outline_width + 1.0
    } else {
        0.0
    };
    let expand = outer_shadow_reach.max(outline_reach) + 1.0;
    let x0 = inst.position[0] - expand;
    let y0 = inst.position[1] - expand;
    let x1 = inst.position[0] + inst.size[0] + expand;
    let y1 = inst.position[1] + inst.size[1] + expand;

    let is_identity_rot = inst.rotation == [0.0, 0.0, 0.0, 1.0];
    let is_identity_scale = inst.scale == [1.0, 1.0, 1.0];
    if is_identity_rot && is_identity_scale && skew_x == 0.0 && skew_y == 0.0 {
        return Some([x0, y0, x1, y1]);
    }

    // Conservatively bound any 2D/3D rotated, scaled, or skewed quad by a
    // square of radius = max corner distance from its pivot.
    let ox = inst.position[0] + inst.transform_origin[0] * inst.size[0];
    let oy = inst.position[1] + inst.transform_origin[1] * inst.size[1];
    let sx = inst.scale[0].abs().max(1.0);
    let sy = inst.scale[1].abs().max(1.0);
    let skew_factor = 1.0 + skew_x.abs() + skew_y.abs();
    let dx = (x0 - ox).abs().max((x1 - ox).abs()) * sx * skew_factor;
    let dy = (y0 - oy).abs().max((y1 - oy).abs()) * sy * skew_factor;
    let radius = dx.hypot(dy);
    Some([ox - radius, oy - radius, ox + radius, oy + radius])
}

#[inline]
fn aabbs_overlap(a: [f32; 4], b: [f32; 4]) -> bool {
    a[0] < b[2] && a[2] > b[0] && a[1] < b[3] && a[3] > b[1]
}

/// Classifies each group's `AlphaMaskRegion` into Tier A (rectangular clip),
/// Tier B (single-pass analytical rounded clip), or Tier C (keep 3-pass RTT).
#[allow(clippy::too_many_arguments)]
fn plan_analytical_rounded_clips<'a>(
    groups: &[ClippedQuadGroup],
    planned_filters: &[Option<FilterLayer>],
    raw_instances: &[Vec<QuadInstance>],
    material: impl Fn(u32) -> Option<&'a crate::backend::materials::QuadMaterial>,
    outer_shadow_reach: impl Fn(u32) -> f32,
    backdrop_config: crate::compositor::BackdropConfig,
    preferences: crate::api::SystemPreferences,
    scale: f32,
) -> Vec<RoundedClipPromotion> {
    let mut promotions: Vec<RoundedClipPromotion> = (0..groups.len())
        .map(|_| RoundedClipPromotion::KeepMask)
        .collect();

    type MaskClusterKey<'a> = (
        [u32; 4],
        [u32; 4],
        Option<usize>,
        Option<u8>,
        bool,
        Option<&'a str>,
    );

    let mut clusters: HashMap<MaskClusterKey<'_>, Vec<usize>> = HashMap::new();
    for (gi, (group, filter)) in groups.iter().zip(planned_filters).enumerate() {
        if filter.is_some() || group.isolated_layer.is_some() || !group.clip_shapes.is_empty() {
            continue;
        }
        let Some(mask) = group.alpha_mask.as_ref() else {
            continue;
        };
        if !matches!(mask.shape, crate::api::Shape::RoundedRect)
            || mask.feather > 0.0
            || mask.bounds[2] <= 0.0
            || mask.bounds[3] <= 0.0
        {
            continue;
        }
        let key: MaskClusterKey<'_> = (
            mask.bounds.map(f32::to_bits),
            mask.corner_radii.map(f32::to_bits),
            group.overlay_index,
            group.screen_layer,
            group.shared_element,
            group.scroll_container_key.as_deref(),
        );
        clusters.entry(key).or_default().push(gi);
    }

    // AA guard around each corner square in logical px: covers the 3x3
    // quadrature footprint (2px at 1x) so no subpixel corner AA can escape.
    const CORNER_AA_PAD: f32 = 2.0;

    for member_indices in clusters.values() {
        let Some(&first_gi) = member_indices.first() else {
            continue;
        };
        let Some(mask) = groups[first_gi].alpha_mask.as_ref() else {
            continue;
        };
        let [mx, my, mw, mh] = mask.bounds;
        let norm_r = normalize_rounded_clip_radii(mask.corner_radii, [mw, mh]);
        let corners: [Option<[f32; 4]>; 4] = [
            (norm_r[0] > 0.0).then_some([
                mx - CORNER_AA_PAD,
                my - CORNER_AA_PAD,
                mx + norm_r[0] + CORNER_AA_PAD,
                my + norm_r[0] + CORNER_AA_PAD,
            ]),
            (norm_r[1] > 0.0).then_some([
                mx + mw - norm_r[1] - CORNER_AA_PAD,
                my - CORNER_AA_PAD,
                mx + mw + CORNER_AA_PAD,
                my + norm_r[1] + CORNER_AA_PAD,
            ]),
            (norm_r[2] > 0.0).then_some([
                mx + mw - norm_r[2] - CORNER_AA_PAD,
                my + mh - norm_r[2] - CORNER_AA_PAD,
                mx + mw + CORNER_AA_PAD,
                my + mh + CORNER_AA_PAD,
            ]),
            (norm_r[3] > 0.0).then_some([
                mx - CORNER_AA_PAD,
                my + mh - norm_r[3] - CORNER_AA_PAD,
                mx + norm_r[3] + CORNER_AA_PAD,
                my + mh + CORNER_AA_PAD,
            ]),
        ];

        let mut corner_hits = [0u32; 4];
        let mut cluster_needs_rtt = false;
        let mut per_group_touching: Vec<Vec<bool>> = Vec::with_capacity(member_indices.len());
        let mut per_group_needs_mask: Vec<bool> = Vec::with_capacity(member_indices.len());

        for &gi in member_indices {
            let insts = &raw_instances[gi];
            let mut touching = vec![false; insts.len()];
            let mut group_has_backdrop = false;
            let mut group_touches_corner = false;
            for (qi, inst) in insts.iter().enumerate() {
                let mat = material(inst.material_id);
                if BackdropNeed::of(inst, mat, backdrop_config, preferences)
                    == BackdropNeed::Composite
                {
                    group_has_backdrop = true;
                    cluster_needs_rtt = true;
                }
                let shadow_reach = outer_shadow_reach(inst.material_id);
                let (skew_x, skew_y) = mat.map_or((0.0, 0.0), |m| (m.skew[0], m.skew[1]));
                let Some(aabb) = quad_conservative_logical_aabb(inst, shadow_reach, skew_x, skew_y)
                else {
                    continue;
                };
                for (ci, corner) in corners.iter().enumerate() {
                    if let Some(c_rect) = corner
                        && aabbs_overlap(aabb, *c_rect)
                    {
                        corner_hits[ci] += 1;
                        touching[qi] = true;
                        group_touches_corner = true;
                        if corner_hits[ci] >= 2 {
                            cluster_needs_rtt = true;
                        }
                    }
                }
            }
            per_group_touching.push(touching);
            per_group_needs_mask.push(group_has_backdrop || group_touches_corner);
        }

        if cluster_needs_rtt {
            // Even when some groups in this mask cluster require the 3-pass RTT
            // (overlapping corner quads or backdrop), any sibling group whose
            // quads do not touch a corner square has mask coverage 1.0 on every
            // painted pixel and promotes cleanly to a plain rectangular clip.
            for (&gi, &needs_mask) in member_indices.iter().zip(&per_group_needs_mask) {
                if !needs_mask {
                    let tightened = intersect_mask_clip(groups[gi].clip_rect, mask.bounds);
                    promotions[gi] = RoundedClipPromotion::PlainRect(tightened);
                }
            }
            continue;
        }

        let any_corner_touched = corner_hits.iter().any(|&c| c > 0);
        let mask_bounds_phys = [mx * scale, my * scale, mw * scale, mh * scale];
        let mask_radii_phys = [
            norm_r[0] * scale,
            norm_r[1] * scale,
            norm_r[2] * scale,
            norm_r[3] * scale,
        ];

        for (&gi, touching_quads) in member_indices.iter().zip(per_group_touching) {
            let tightened = intersect_mask_clip(groups[gi].clip_rect, mask.bounds);
            promotions[gi] = if any_corner_touched {
                RoundedClipPromotion::Analytical {
                    tightened_clip: tightened,
                    mask_bounds_phys,
                    mask_radii_phys,
                    touching_quads,
                }
            } else {
                RoundedClipPromotion::PlainRect(tightened)
            };
        }
    }

    promotions
}

/// Post-split rounded-clip promotion over `(mask, phase, z_band)` buckets.
///
/// Groups split across z-band cuts or lifted to `RenderLayer::Overlay` are
/// composited in separate render passes regardless, so a standalone piece
/// whose own `(phase, z_band)` bucket has no backdrop and at most one
/// corner-touching quad per corner produces identical output via analytical
/// rounded-rect clipping without allocating an alpha-mask RTT pair.
#[allow(clippy::too_many_arguments)]
fn promote_post_split_rounded_masks<'a>(
    converted_groups: &mut Vec<ConvertedGroup>,
    phase_cuts: &PhaseCuts,
    material: impl Fn(u32) -> Option<&'a crate::backend::materials::QuadMaterial>,
    outer_shadow_reach: impl Fn(u32) -> f32,
    backdrop_config: crate::compositor::BackdropConfig,
    preferences: crate::api::SystemPreferences,
    scale: f32,
) {
    type SplitClusterKey = (
        [u32; 4],
        [u32; 4],
        Option<usize>,
        Option<u8>,
        bool,
        Option<std::sync::Arc<str>>,
        u32,
    );

    let mut clusters: HashMap<SplitClusterKey, Vec<usize>> = HashMap::new();
    for (gi, cg) in converted_groups.iter().enumerate() {
        if cg.filter.is_some()
            || cg.isolated_layer.is_some()
            || !cg.clip_shapes.is_empty()
            || cg.instances.is_empty()
        {
            continue;
        }
        let Some(mask) = cg.alpha_mask.as_ref() else {
            continue;
        };
        if !matches!(mask.shape, crate::api::Shape::RoundedRect)
            || mask.feather > 0.0
            || mask.bounds[2] <= 0.0
            || mask.bounds[3] <= 0.0
        {
            continue;
        }
        let cuts = phase_cuts.for_group(
            cg.overlay_index,
            cg.screen_layer,
            cg.shared_element,
            cg.scroll_container_key.as_deref(),
        );
        let z_band = crate::compositor::z_band::band_of(
            cuts,
            crate::compositor::z_band::ZOrder::new(cg.instances[0].position[2], cg.call_order),
        );
        let key: SplitClusterKey = (
            mask.bounds.map(f32::to_bits),
            mask.corner_radii.map(f32::to_bits),
            cg.overlay_index,
            cg.screen_layer,
            cg.shared_element,
            cg.scroll_container_key.clone(),
            z_band,
        );
        clusters.entry(key).or_default().push(gi);
    }

    const CORNER_AA_PAD: f32 = 2.0;

    // Leading/trailing non-corner interior splits collected by original group
    // index and applied once after cluster analysis so indices stay stable.
    struct EdgeInteriorSplit {
        tightened_clip: [f32; 4],
        phys_clip: [f32; 4],
        split_leading: bool,
        split_trailing: bool,
        touching: Vec<bool>,
    }
    let mut edge_splits: HashMap<usize, EdgeInteriorSplit> = HashMap::new();

    for member_indices in clusters.values() {
        let Some(&first_gi) = member_indices.first() else {
            continue;
        };
        let Some(mask) = converted_groups[first_gi].alpha_mask.clone() else {
            continue;
        };
        let [mx, my, mw, mh] = mask.bounds;
        let norm_r = normalize_rounded_clip_radii(mask.corner_radii, [mw, mh]);
        let corners: [Option<[f32; 4]>; 4] = [
            (norm_r[0] > 0.0).then_some([
                mx - CORNER_AA_PAD,
                my - CORNER_AA_PAD,
                mx + norm_r[0] + CORNER_AA_PAD,
                my + norm_r[0] + CORNER_AA_PAD,
            ]),
            (norm_r[1] > 0.0).then_some([
                mx + mw - norm_r[1] - CORNER_AA_PAD,
                my - CORNER_AA_PAD,
                mx + mw + CORNER_AA_PAD,
                my + norm_r[1] + CORNER_AA_PAD,
            ]),
            (norm_r[2] > 0.0).then_some([
                mx + mw - norm_r[2] - CORNER_AA_PAD,
                my + mh - norm_r[2] - CORNER_AA_PAD,
                mx + mw + CORNER_AA_PAD,
                my + mh + CORNER_AA_PAD,
            ]),
            (norm_r[3] > 0.0).then_some([
                mx - CORNER_AA_PAD,
                my + mh - norm_r[3] - CORNER_AA_PAD,
                mx + norm_r[3] + CORNER_AA_PAD,
                my + mh + CORNER_AA_PAD,
            ]),
        ];

        let mut corner_hits = [0u32; 4];
        let mut cluster_needs_rtt = false;
        let mut per_group_touching: Vec<Vec<bool>> = Vec::with_capacity(member_indices.len());
        let mut per_group_needs_mask: Vec<bool> = Vec::with_capacity(member_indices.len());
        let mut per_group_has_backdrop: Vec<bool> = Vec::with_capacity(member_indices.len());

        for &gi in member_indices {
            let insts = &converted_groups[gi].instances;
            let mut touching = vec![false; insts.len()];
            let mut group_has_backdrop = false;
            let mut group_touches_corner = false;
            for (qi, inst) in insts.iter().enumerate() {
                let mat = material(inst.material_id);
                if BackdropNeed::of(inst, mat, backdrop_config, preferences)
                    == BackdropNeed::Composite
                {
                    group_has_backdrop = true;
                    cluster_needs_rtt = true;
                }
                let shadow_reach = outer_shadow_reach(inst.material_id);
                let (skew_x, skew_y) = mat.map_or((0.0, 0.0), |m| (m.skew[0], m.skew[1]));
                let Some(aabb) = quad_conservative_logical_aabb(inst, shadow_reach, skew_x, skew_y)
                else {
                    continue;
                };
                for (ci, corner) in corners.iter().enumerate() {
                    if let Some(c_rect) = corner
                        && aabbs_overlap(aabb, *c_rect)
                    {
                        corner_hits[ci] += 1;
                        touching[qi] = true;
                        group_touches_corner = true;
                        if corner_hits[ci] >= 2 {
                            cluster_needs_rtt = true;
                        }
                    }
                }
            }
            per_group_touching.push(touching);
            per_group_needs_mask.push(group_has_backdrop || group_touches_corner);
            per_group_has_backdrop.push(group_has_backdrop);
        }

        if cluster_needs_rtt {
            let mut first_kept_pos: Option<usize> = None;
            let mut last_kept_pos: Option<usize> = None;
            for (pos, (&gi, &needs_mask)) in
                member_indices.iter().zip(&per_group_needs_mask).enumerate()
            {
                if !needs_mask {
                    let cg = &mut converted_groups[gi];
                    let tightened = intersect_mask_clip(cg.clip_rect, mask.bounds);
                    cg.clip_rect = Some(tightened);
                    cg.alpha_mask = None;
                    let phys_clip = physical_clip(Some(tightened), scale);
                    for inst in &mut cg.instances {
                        inst.clip_rect = phys_clip;
                    }
                } else {
                    if first_kept_pos.is_none() {
                        first_kept_pos = Some(pos);
                    }
                    last_kept_pos = Some(pos);
                }
            }

            // Split leading non-corner interior quads off the first kept group
            // and trailing non-corner interior quads off the last kept group
            // when backdrop-free. All corner-touching quads stay contiguous in
            // the same coalesced RTT so overlapping corner pixels never fringe.
            if let (Some(first_pos), Some(last_pos)) = (first_kept_pos, last_kept_pos) {
                for pos in [first_pos, last_pos] {
                    if per_group_has_backdrop[pos] {
                        continue;
                    }
                    let gi = member_indices[pos];
                    let split_leading = pos == first_pos;
                    let split_trailing = pos == last_pos;
                    let entry = edge_splits.entry(gi).or_insert_with(|| {
                        let tightened =
                            intersect_mask_clip(converted_groups[gi].clip_rect, mask.bounds);
                        EdgeInteriorSplit {
                            tightened_clip: tightened,
                            phys_clip: physical_clip(Some(tightened), scale),
                            split_leading: false,
                            split_trailing: false,
                            touching: std::mem::take(&mut per_group_touching[pos]),
                        }
                    });
                    entry.split_leading |= split_leading;
                    entry.split_trailing |= split_trailing;
                }
            }
            continue;
        }

        let any_corner_touched = corner_hits.iter().any(|&c| c > 0);
        let mask_bounds_phys = [mx * scale, my * scale, mw * scale, mh * scale];
        let mask_radii_phys = [
            norm_r[0] * scale,
            norm_r[1] * scale,
            norm_r[2] * scale,
            norm_r[3] * scale,
        ];

        for (&gi, touching_quads) in member_indices.iter().zip(per_group_touching) {
            let cg = &mut converted_groups[gi];
            let tightened = intersect_mask_clip(cg.clip_rect, mask.bounds);
            cg.clip_rect = Some(tightened);
            cg.alpha_mask = None;
            let phys_clip = physical_clip(Some(tightened), scale);
            for (inst, touches) in cg.instances.iter_mut().zip(touching_quads) {
                inst.clip_rect = phys_clip;
                if any_corner_touched && touches {
                    inst.rounded_clip_rect = mask_bounds_phys;
                    inst.rounded_clip_radii = mask_radii_phys;
                }
            }
        }
    }

    if edge_splits.is_empty() {
        return;
    }

    let original = std::mem::take(converted_groups);
    converted_groups.reserve(original.len() + edge_splits.len() * 2);
    for (gi, mut cg) in original.into_iter().enumerate() {
        let Some(split) = edge_splits.remove(&gi) else {
            converted_groups.push(cg);
            continue;
        };
        let Some(first_touch) = split.touching.iter().position(|&t| t) else {
            converted_groups.push(cg);
            continue;
        };
        let Some(last_touch) = split.touching.iter().rposition(|&t| t) else {
            converted_groups.push(cg);
            continue;
        };

        let lead_end = if split.split_leading { first_touch } else { 0 };
        let trail_start = if split.split_trailing {
            last_touch + 1
        } else {
            cg.instances.len()
        };

        if lead_end == 0 && trail_start == cg.instances.len() {
            converted_groups.push(cg);
            continue;
        }

        let mut trailing = cg.instances.split_off(trail_start);
        let middle = cg.instances.split_off(lead_end);
        let mut leading = std::mem::take(&mut cg.instances);

        let make_plain = |template: &ConvertedGroup, mut insts: Vec<QuadInstance>| {
            for inst in &mut insts {
                inst.clip_rect = split.phys_clip;
            }
            ConvertedGroup {
                clip_rect: Some(split.tightened_clip),
                clip_shapes: Vec::new(),
                alpha_mask: None,
                overlay_index: template.overlay_index,
                screen_layer: template.screen_layer,
                shared_element: template.shared_element,
                instances: insts,
                scroll_container_key: template.scroll_container_key.clone(),
                filter: template.filter.clone(),
                view_mask_converted: None,
                isolated_layer: template.isolated_layer.clone(),
                call_order: template.call_order,
            }
        };

        if !leading.is_empty() {
            converted_groups.push(make_plain(&cg, std::mem::take(&mut leading)));
        }
        cg.instances = middle;
        let has_trailing = !trailing.is_empty();
        let trailing_group = has_trailing.then(|| make_plain(&cg, std::mem::take(&mut trailing)));
        converted_groups.push(cg);
        if let Some(tg) = trailing_group {
            converted_groups.push(tg);
        }
    }
}

/// Returns `true` when a quad group should be split across z-band `cuts`.
///
/// Filter and isolated layers composite their whole subtree atomically and
/// cannot split. Alpha-masked rounded clips (e.g. rounded cards/artboards)
/// can split cleanly because each band reapplies the same mask region.
fn group_straddles_z_band(
    cuts: &[crate::compositor::z_band::ZOrder],
    has_filter: bool,
    has_isolated_layer: bool,
    call_order: u32,
    instances: &[QuadInstance],
) -> bool {
    if cuts.is_empty() || has_filter || has_isolated_layer {
        return false;
    }
    instances.windows(2).any(|w| {
        crate::compositor::z_band::band_of(
            cuts,
            crate::compositor::z_band::ZOrder::new(w[0].position[2], call_order),
        ) != crate::compositor::z_band::band_of(
            cuts,
            crate::compositor::z_band::ZOrder::new(w[1].position[2], call_order),
        )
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
        let cuts = [crate::compositor::z_band::ZOrder::new(0.0, 0)];
        let instances = [quad_at_z(0.0), quad_at_z(21.0), quad_at_z(22.0)];
        assert!(group_straddles_z_band(&cuts, false, false, 0, &instances));
        // Filter and isolated layers stay atomic.
        assert!(!group_straddles_z_band(&cuts, true, false, 0, &instances));
        assert!(!group_straddles_z_band(&cuts, false, true, 0, &instances));
    }

    fn rounded_mask(bounds: [f32; 4], radii: [f32; 4], feather: f32) -> AlphaMaskRegion {
        AlphaMaskRegion {
            shape: crate::api::Shape::RoundedRect,
            bounds,
            corner_radii: radii,
            feather,
        }
    }

    fn quad_rect(x: f32, y: f32, w: f32, h: f32) -> QuadInstance {
        QuadInstance {
            position: [x, y, 0.0],
            size: [w, h],
            ..QuadInstance::default()
        }
    }

    #[test]
    fn analytical_rounded_clip_tier_a_inset_quad_becomes_plain_rect() {
        let mask = rounded_mask([0.0, 0.0, 200.0, 100.0], [12.0; 4], 0.0);
        let groups = [ClippedQuadGroup {
            alpha_mask: Some(mask),
            ..Default::default()
        }];
        // Quad strictly inset past all 12px + 2px corner squares.
        let raw = vec![vec![quad_rect(20.0, 20.0, 160.0, 60.0)]];
        let filters = vec![None];
        let res = plan_analytical_rounded_clips(
            &groups,
            &filters,
            &raw,
            |_| None,
            |_| 0.0,
            crate::compositor::BackdropConfig::default(),
            crate::api::SystemPreferences::default(),
            2.0,
        );
        assert_eq!(
            res,
            vec![RoundedClipPromotion::PlainRect([0.0, 0.0, 200.0, 100.0])]
        );
    }

    #[test]
    fn analytical_rounded_clip_tier_b_single_corner_quad_uses_analytical() {
        let mask = rounded_mask([10.0, 20.0, 200.0, 100.0], [12.0; 4], 0.0);
        let groups = [ClippedQuadGroup {
            alpha_mask: Some(mask),
            ..Default::default()
        }];
        // Quad 0 touches top-left/top-right corners; Quad 1 is strictly inset.
        let raw = vec![vec![
            quad_rect(10.0, 20.0, 200.0, 24.0),
            quad_rect(40.0, 50.0, 100.0, 20.0),
        ]];
        let filters = vec![None];
        let res = plan_analytical_rounded_clips(
            &groups,
            &filters,
            &raw,
            |_| None,
            |_| 0.0,
            crate::compositor::BackdropConfig::default(),
            crate::api::SystemPreferences::default(),
            2.0,
        );
        assert_eq!(
            res,
            vec![RoundedClipPromotion::Analytical {
                tightened_clip: [10.0, 20.0, 200.0, 100.0],
                mask_bounds_phys: [20.0, 40.0, 400.0, 200.0],
                mask_radii_phys: [24.0; 4],
                touching_quads: vec![true, false],
            }]
        );
    }

    #[test]
    fn analytical_rounded_clip_tier_c_overlapping_corner_quads_keep_rtt_mask() {
        let mask = rounded_mask([0.0, 0.0, 200.0, 100.0], [12.0; 4], 0.0);
        let groups = [ClippedQuadGroup {
            alpha_mask: Some(mask),
            ..Default::default()
        }];
        // Two overlapping quads both reach the top-left corner: must keep RTT
        // to avoid alpha double-attenuation fringing.
        let raw = vec![vec![
            quad_rect(0.0, 0.0, 200.0, 100.0),
            quad_rect(0.0, 0.0, 80.0, 100.0),
        ]];
        let filters = vec![None];
        let res = plan_analytical_rounded_clips(
            &groups,
            &filters,
            &raw,
            |_| None,
            |_| 0.0,
            crate::compositor::BackdropConfig::default(),
            crate::api::SystemPreferences::default(),
            2.0,
        );
        assert_eq!(res, vec![RoundedClipPromotion::KeepMask]);
    }

    #[test]
    fn analytical_rounded_clip_tier_c_still_promotes_interior_sibling_groups() {
        let mask = rounded_mask([0.0, 0.0, 200.0, 100.0], [12.0; 4], 0.0);
        let groups = [
            ClippedQuadGroup {
                alpha_mask: Some(mask.clone()),
                ..Default::default()
            },
            ClippedQuadGroup {
                alpha_mask: Some(mask),
                ..Default::default()
            },
        ];
        // Group 0 has two overlapping quads on the top-left corner (keeps RTT);
        // Group 1 sits strictly in the interior and promotes to PlainRect.
        let raw = vec![
            vec![
                quad_rect(0.0, 0.0, 200.0, 100.0),
                quad_rect(0.0, 0.0, 80.0, 100.0),
            ],
            vec![quad_rect(40.0, 30.0, 100.0, 40.0)],
        ];
        let filters = vec![None, None];
        let res = plan_analytical_rounded_clips(
            &groups,
            &filters,
            &raw,
            |_| None,
            |_| 0.0,
            crate::compositor::BackdropConfig::default(),
            crate::api::SystemPreferences::default(),
            2.0,
        );
        assert_eq!(
            res,
            vec![
                RoundedClipPromotion::KeepMask,
                RoundedClipPromotion::PlainRect([0.0, 0.0, 200.0, 100.0]),
            ]
        );
    }

    #[test]
    fn analytical_rounded_clip_keeps_mask_for_feathered_or_ellipse() {
        let feathered = rounded_mask([0.0, 0.0, 100.0, 100.0], [12.0; 4], 4.0);
        let ellipse = AlphaMaskRegion {
            shape: crate::api::Shape::Ellipse,
            bounds: [0.0, 0.0, 100.0, 100.0],
            corner_radii: [0.0; 4],
            feather: 0.0,
        };
        let groups = [
            ClippedQuadGroup {
                alpha_mask: Some(feathered),
                ..Default::default()
            },
            ClippedQuadGroup {
                alpha_mask: Some(ellipse),
                ..Default::default()
            },
        ];
        let raw = vec![vec![quad_rect(30.0, 30.0, 40.0, 40.0)]; 2];
        let filters = vec![None, None];
        let res = plan_analytical_rounded_clips(
            &groups,
            &filters,
            &raw,
            |_| None,
            |_| 0.0,
            crate::compositor::BackdropConfig::default(),
            crate::api::SystemPreferences::default(),
            1.0,
        );
        assert_eq!(
            res,
            vec![
                RoundedClipPromotion::KeepMask,
                RoundedClipPromotion::KeepMask
            ]
        );
    }

    #[test]
    fn promote_post_split_extracts_leading_and_trailing_interior_quads_off_keep_mask() {
        let mask = rounded_mask([0.0, 0.0, 400.0, 400.0], [20.0; 4], 0.0);
        let mut converted = vec![ConvertedGroup {
            clip_rect: None,
            clip_shapes: Vec::new(),
            alpha_mask: Some(mask),
            overlay_index: None,
            screen_layer: None,
            shared_element: false,
            instances: vec![
                // 2 leading interior quads (no corner overlap)
                quad_rect(100.0, 100.0, 40.0, 40.0),
                quad_rect(160.0, 100.0, 40.0, 40.0),
                // 2 overlapping corner-touching quads (forces KeepMask)
                quad_rect(0.0, 0.0, 30.0, 30.0),
                quad_rect(2.0, 2.0, 28.0, 28.0),
                // 3 trailing interior quads (no corner overlap)
                quad_rect(120.0, 180.0, 40.0, 40.0),
                quad_rect(180.0, 180.0, 40.0, 40.0),
                quad_rect(240.0, 180.0, 40.0, 40.0),
            ],
            scroll_container_key: None,
            filter: None,
            view_mask_converted: None,
            isolated_layer: None,
            call_order: 0,
        }];

        let empty_cuts = PhaseCuts {
            main: Vec::new(),
            screen: Vec::new(),
            shared: Vec::new(),
            overlay: Vec::new(),
            scroll: HashMap::new(),
        };
        promote_post_split_rounded_masks(
            &mut converted,
            &empty_cuts,
            |_| None,
            |_| 0.0,
            crate::compositor::BackdropConfig::default(),
            crate::api::SystemPreferences::default(),
            2.0,
        );

        assert_eq!(converted.len(), 3);
        assert!(converted[0].alpha_mask.is_none());
        assert_eq!(converted[0].instances.len(), 2);
        assert_eq!(converted[0].clip_rect, Some([0.0, 0.0, 400.0, 400.0]));

        assert!(converted[1].alpha_mask.is_some());
        assert_eq!(converted[1].instances.len(), 2);

        assert!(converted[2].alpha_mask.is_none());
        assert_eq!(converted[2].instances.len(), 3);
        assert_eq!(converted[2].clip_rect, Some([0.0, 0.0, 400.0, 400.0]));
    }
}
