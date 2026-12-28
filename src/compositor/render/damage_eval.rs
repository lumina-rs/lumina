//! Frame damage evaluation and backdrop blur cache selection for the unified render path.

#[cfg(feature = "text")]
use std::collections::HashMap;
use std::collections::HashSet;
use std::hash::{Hash, Hasher};

use crate::backend::buffers::QuadInstance;
use crate::backend::pipelines::SdfFrameUniforms;
use crate::backend::textures::TextureManager;
use crate::compositor::Compositor;
use crate::compositor::backdrop::BackdropRegion;
#[cfg(feature = "text-sdf")]
use crate::compositor::damage::sdf_glyph_painted_item;
use crate::compositor::damage::{
    ItemHashContext, SceneFrameGlobals, backdrop_composite_hash, composite_painted_item,
    hash_f32_slice, logical_quad_painted_item,
};
#[cfg(feature = "text")]
use crate::compositor::damage::{
    apply_plane_3d_to_glyph_item, plain_glyph_painted_item, styled_glyph_painted_item,
    vibrant_glyph_painted_item,
};
use crate::compositor::error::CompositorError;
use crate::compositor::region_blur_pool::{ExpandedRect, PlacedRegion};
use crate::compositor::state::{RenderBatch, SortedRenderData};
use crate::engine::{DamageRegion, PhysicalDamage};
use crate::hash::FastHasher;

use super::ContentSelector;
#[cfg(feature = "text")]
use super::TextBatchRange;

/// Physical radius (in device pixels) sampled by caustic shadows in `sdf.wgsl`.
const CAUSTIC_SHADOW_SAMPLE_RADIUS_PX: u32 = 6;

/// Largest quad count on the unclipped flat path that runs automatic per-item
/// damage hashing and paint-order diffing. Past this count, CPU hashing costs
/// exceed the GPU tile fill cost of a full-viewport redraw because the simple
/// path submits the full instance buffer regardless of scissor.
pub(crate) const AUTO_DAMAGE_MAX_QUADS: usize = 8_192;

impl Compositor {
    pub(crate) fn scene_frame_globals(
        &self,
        clear_color: wgpu::Color,
        clipped_path: bool,
    ) -> SceneFrameGlobals {
        #[cfg(feature = "text")]
        let text_blend_space = self.state.text.text_blend_space;
        #[cfg(not(feature = "text"))]
        let text_blend_space = crate::backend::BlendSpace::Srgb;

        SceneFrameGlobals {
            physical_size: self.state.physical_size,
            scale_bits: self.state.scale_factor.to_bits(),
            clear_color_bits: SceneFrameGlobals::encode_color(clear_color),
            blend_space: self.blend_space(),
            text_blend_space,
            debug_mode: self.state.debug_mode,
            preferences: self.state.preferences,
            feedback_enabled: self.state.feedback_config.is_some(),
            clipped_path,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn compute_simple_frame_damage(
        &mut self,
        explicit_damage: Option<&DamageRegion>,
        clear_color: wgpu::Color,
        frame_uniforms: &SdfFrameUniforms,
        has_custom_texture_bind_group: bool,
        textures: Option<&TextureManager>,
        render_data: &SortedRenderData,
        #[cfg(feature = "text")] text_ranges: &HashMap<usize, TextBatchRange>,
    ) -> Result<PhysicalDamage, CompositorError> {
        let (width, height) = self.state.physical_size;
        let scale = self.state.scale_factor;

        if let Some(logical_d) = explicit_damage {
            let out_dmg = if self.state.scene_damage.is_persistent_scene_valid() {
                PhysicalDamage::from_logical(logical_d, scale, width, height)
            } else {
                PhysicalDamage::full(width, height)
            };
            self.state
                .scene_damage
                .record_explicit_frame(out_dmg, (width, height), 0, 0);
            return Ok(out_dmg);
        }

        if render_data.sorted_quads.len() > AUTO_DAMAGE_MAX_QUADS {
            let full = PhysicalDamage::full(width, height);
            self.state
                .scene_damage
                .record_explicit_frame(full, (width, height), 0, 0);
            return Ok(full);
        }

        let globals = self.scene_frame_globals(clear_color, false);
        self.state.scene_damage.begin_frame(globals);

        self.push_selected_batches_to_damage(
            &ContentSelector::All,
            false,
            frame_uniforms,
            has_custom_texture_bind_group,
            textures,
            render_data,
            #[cfg(feature = "text")]
            text_ranges,
        )?;

        let out_dmg = self.state.scene_damage.finish_items();
        self.state
            .scene_damage
            .record_stats_and_clear(out_dmg, (width, height), 0, 0);
        Ok(out_dmg)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn compute_solid_backdrop_frame_damage(
        &mut self,
        explicit_damage: Option<&DamageRegion>,
        clear_color: wgpu::Color,
        frame_uniforms: &SdfFrameUniforms,
        has_custom_texture_bind_group: bool,
        textures: Option<&TextureManager>,
        render_data: &SortedRenderData,
        #[cfg(feature = "text")] text_ranges: &HashMap<usize, TextBatchRange>,
        solid_quads: &[QuadInstance],
    ) -> Result<PhysicalDamage, CompositorError> {
        let (width, height) = self.state.physical_size;
        let scale = self.state.scale_factor;

        if let Some(logical_d) = explicit_damage {
            let out_dmg = if self.state.scene_damage.is_persistent_scene_valid() {
                PhysicalDamage::from_logical(logical_d, scale, width, height)
            } else {
                PhysicalDamage::full(width, height)
            };
            self.state
                .scene_damage
                .record_explicit_frame(out_dmg, (width, height), 0, 0);
            return Ok(out_dmg);
        }

        if render_data.sorted_quads.len() + solid_quads.len() > AUTO_DAMAGE_MAX_QUADS {
            let full = PhysicalDamage::full(width, height);
            self.state
                .scene_damage
                .record_explicit_frame(full, (width, height), 0, 0);
            return Ok(full);
        }

        let globals = self.scene_frame_globals(clear_color, false);
        self.state.scene_damage.begin_frame(globals);

        self.push_selected_batches_to_damage(
            &ContentSelector::BelowContentBoundary,
            false,
            frame_uniforms,
            has_custom_texture_bind_group,
            textures,
            render_data,
            #[cfg(feature = "text")]
            text_ranges,
        )?;

        {
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            let item_ctx = ItemHashContext {
                resources,
                textures,
                has_custom_texture_bind_group: false,
                viewport: (width, height),
                scale_factor: scale,
                debug_mode: self.state.debug_mode,
                cursor_xy_bits: Some([
                    frame_uniforms.cursor_x.to_bits(),
                    frame_uniforms.cursor_y.to_bits(),
                ]),
                shader_time_bits: frame_uniforms.time.to_bits(),
                frame_number: self.frame_number,
            };
            for q in solid_quads {
                self.state
                    .scene_damage
                    .push_item(logical_quad_painted_item(q, &item_ctx, None));
            }
        }

        self.push_selected_batches_to_damage(
            &ContentSelector::AtOrAboveContentBoundary,
            false,
            frame_uniforms,
            has_custom_texture_bind_group,
            textures,
            render_data,
            #[cfg(feature = "text")]
            text_ranges,
        )?;

        let out_dmg = self.state.scene_damage.finish_items();
        self.state
            .scene_damage
            .record_stats_and_clear(out_dmg, (width, height), 0, 0);
        Ok(out_dmg)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn compute_backdrop_frame_damage(
        &mut self,
        explicit_damage: Option<&DamageRegion>,
        clear_color: wgpu::Color,
        frame_uniforms: &SdfFrameUniforms,
        time: f64,
        has_custom_texture_bind_group: bool,
        textures: Option<&TextureManager>,
        render_data: &SortedRenderData,
        #[cfg(feature = "text")] text_ranges: &HashMap<usize, TextBatchRange>,
        regions: &[BackdropRegion],
        expanded_rects: &[ExpandedRect],
        placed_rects: &[PlacedRegion],
        fallbacks: &[(usize, QuadInstance)],
        has_caustic_shadows: bool,
    ) -> Result<(PhysicalDamage, PhysicalDamage, HashSet<usize>), CompositorError> {
        let (width, height) = self.state.physical_size;
        let scale = self.state.scale_factor;
        let logical_dims = (width as f32 / scale, height as f32 / scale);
        let shader_time_bits = crate::backend::pipelines::shader_time(time).to_bits();

        self.state.blur_results_in_a.clear();
        let mut cached = HashSet::new();

        if let Some(logical_d) = explicit_damage {
            if !self.state.scene_damage.is_persistent_scene_valid()
                || !self.state.scene_damage.is_persistent_backdrop_scene_valid()
            {
                let full = PhysicalDamage::full(width, height);
                self.state.scene_damage.record_explicit_frame(
                    full,
                    (width, height),
                    0,
                    regions.len() as u32,
                );
                return Ok((full, full, cached));
            }

            let explicit_phys = PhysicalDamage::from_logical(logical_d, scale, width, height);
            let mut out_region = explicit_phys.0;
            let mut scn_region = explicit_phys.0;

            for (i, region) in regions.iter().enumerate() {
                let source_uv = expanded_rects[i].source_uv_rect(logical_dims);
                let placed = &placed_rects[i];
                let progressive = region.config.ramp.map(|ramp| {
                    crate::compositor::backdrop::ProgressiveBackdrop::for_region(
                        ramp,
                        region.config.blur_radius,
                        placed,
                    )
                });
                let (_, comp_scissor, _) =
                    super::backdrop_subpass::region_physical_bounds(region, scale, width, height);

                let hit = self.state.blur_cache.get(&i).and_then(|entry| {
                    let params_match = !entry.source_is_scene
                        && entry.algorithm == region.config.algorithm
                        && (entry.radius - region.config.blur_radius).abs() < f32::EPSILON
                        && entry.filter_space == region.config.filter_space
                        && entry.progressive == progressive
                        && (entry.texel_scale - placed.texel_scale).abs() < f32::EPSILON
                        && entry.source_rect == source_uv
                        && entry.dest_rect == placed.dest_rect;
                    (params_match && !explicit_phys.0.overlaps_uv_rect(source_uv, width, height))
                        .then_some(entry.result_in_a)
                });

                if let Some(result_in_a) = hit {
                    self.state.blur_results_in_a.insert(i, result_in_a);
                    cached.insert(i);
                } else {
                    let capture_phys = uv_rect_to_physical_damage(source_uv, width, height);
                    scn_region = scn_region.union(&capture_phys).clamp(width, height);
                    let comp_dmg = DamageRegion::new(
                        comp_scissor[0],
                        comp_scissor[1],
                        comp_scissor[2],
                        comp_scissor[3],
                    );
                    out_region = out_region.union(&comp_dmg).clamp(width, height);
                }
            }

            if has_caustic_shadows && !out_region.is_empty() {
                scn_region = scn_region
                    .union(&out_region.expand(CAUSTIC_SHADOW_SAMPLE_RADIUS_PX))
                    .clamp(width, height);
            }

            let out_dmg = PhysicalDamage(out_region);
            let scn_dmg = PhysicalDamage(scn_region);
            let hits = cached.len() as u32;
            let misses = (regions.len() - cached.len()) as u32;
            self.state
                .scene_damage
                .record_explicit_frame(out_dmg, (width, height), hits, misses);
            return Ok((out_dmg, scn_dmg, cached));
        }

        // Automatic scene & backdrop damage tracking.
        let globals = self.scene_frame_globals(clear_color, false);
        self.state.scene_damage.begin_frame(globals);

        self.push_selected_batches_to_damage(
            &ContentSelector::BelowContentBoundary,
            true,
            frame_uniforms,
            has_custom_texture_bind_group,
            textures,
            render_data,
            #[cfg(feature = "text")]
            text_ranges,
        )?;

        let raw_bg_dmg = self.state.scene_damage.finish_bg_items((width, height));
        let mut scn_dmg = raw_bg_dmg;

        let mut fb_cursor = 0;
        let push_fallbacks_up_to = |limit: usize,
                                    fb_cursor: &mut usize,
                                    this: &mut Compositor|
         -> Result<(), CompositorError> {
            let resources = this
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            let item_ctx = ItemHashContext {
                resources,
                textures,
                has_custom_texture_bind_group: false,
                viewport: (width, height),
                scale_factor: scale,
                debug_mode: this.state.debug_mode,
                cursor_xy_bits: Some([
                    frame_uniforms.cursor_x.to_bits(),
                    frame_uniforms.cursor_y.to_bits(),
                ]),
                shader_time_bits: frame_uniforms.time.to_bits(),
                frame_number: this.frame_number,
            };
            while *fb_cursor < fallbacks.len() && fallbacks[*fb_cursor].0 <= limit {
                let q = &fallbacks[*fb_cursor].1;
                this.state
                    .scene_damage
                    .push_item(logical_quad_painted_item(q, &item_ctx, None));
                *fb_cursor += 1;
            }
            Ok(())
        };

        for (i, region) in regions.iter().enumerate() {
            push_fallbacks_up_to(i, &mut fb_cursor, self)?;

            let source_uv = expanded_rects[i].source_uv_rect(logical_dims);
            let placed = &placed_rects[i];
            let progressive = region.config.ramp.map(|ramp| {
                crate::compositor::backdrop::ProgressiveBackdrop::for_region(
                    ramp,
                    region.config.blur_radius,
                    placed,
                )
            });
            let (phys_rect, comp_scissor, corner_radii) =
                super::backdrop_subpass::region_physical_bounds(region, scale, width, height);

            let hit = self.state.blur_cache.get(&i).and_then(|entry| {
                let params_match = !entry.source_is_scene
                    && entry.algorithm == region.config.algorithm
                    && (entry.radius - region.config.blur_radius).abs() < f32::EPSILON
                    && entry.filter_space == region.config.filter_space
                    && entry.progressive == progressive
                    && (entry.texel_scale - placed.texel_scale).abs() < f32::EPSILON
                    && entry.source_rect == source_uv
                    && entry.dest_rect == placed.dest_rect;
                (params_match && !raw_bg_dmg.0.overlaps_uv_rect(source_uv, width, height))
                    .then_some((entry.result_in_a, entry.generation))
            });

            let blur_gen = if let Some((result_in_a, generation)) = hit {
                self.state.blur_results_in_a.insert(i, result_in_a);
                cached.insert(i);
                generation
            } else {
                let capture_phys = uv_rect_to_physical_damage(source_uv, width, height);
                scn_dmg = PhysicalDamage(scn_dmg.0.union(&capture_phys).clamp(width, height));
                self.frame_number
            };

            let shape_hash = {
                let mut h = FastHasher::default();
                let (st, pid, vc) = region.shape.lower();
                (
                    st,
                    vc,
                    region.rotation.to_bits(),
                    region.opacity.to_bits(),
                    blur_gen,
                )
                    .hash(&mut h);
                hash_f32_slice(&mut h, &source_uv);
                if let Some(ref plane) = region.transform_3d {
                    plane.hash_bits(&mut h);
                }
                if pid != 0
                    && let Some(resources) = self.resources.as_ref()
                {
                    resources.polygons.content_key(pid).hash(&mut h);
                }
                h.finish()
            };
            let comp_hash = backdrop_composite_hash(
                &region.config,
                phys_rect,
                comp_scissor,
                corner_radii,
                shape_hash,
                shader_time_bits,
                self.frame_number,
            );
            let comp_bounds = DamageRegion::new(
                comp_scissor[0],
                comp_scissor[1],
                comp_scissor[2],
                comp_scissor[3],
            )
            .clamp(width, height);
            self.state
                .scene_damage
                .push_item(composite_painted_item(0x20, comp_hash, comp_bounds));
        }

        push_fallbacks_up_to(usize::MAX, &mut fb_cursor, self)?;

        self.push_selected_batches_to_damage(
            &ContentSelector::AtOrAboveContentBoundary,
            false,
            frame_uniforms,
            has_custom_texture_bind_group,
            textures,
            render_data,
            #[cfg(feature = "text")]
            text_ranges,
        )?;

        let out_dmg = self.state.scene_damage.finish_items();
        if has_caustic_shadows && !out_dmg.is_empty() {
            scn_dmg = PhysicalDamage(
                scn_dmg
                    .0
                    .union(&out_dmg.0.expand(CAUSTIC_SHADOW_SAMPLE_RADIUS_PX))
                    .clamp(width, height),
            );
        }

        let hits = cached.len() as u32;
        let misses = (regions.len() - cached.len()) as u32;
        self.state
            .scene_damage
            .record_stats_and_clear(out_dmg, (width, height), hits, misses);
        Ok((out_dmg, scn_dmg, cached))
    }

    #[allow(clippy::too_many_arguments)]
    fn push_selected_batches_to_damage(
        &mut self,
        selector: &ContentSelector,
        also_push_to_bg: bool,
        frame_uniforms: &SdfFrameUniforms,
        has_custom_texture_bind_group: bool,
        textures: Option<&TextureManager>,
        render_data: &SortedRenderData,
        #[cfg(feature = "text")] text_ranges: &HashMap<usize, TextBatchRange>,
    ) -> Result<(), CompositorError> {
        let (width, height) = self.state.physical_size;
        let scale = self.state.scale_factor;
        let debug_mode = self.state.debug_mode;

        #[cfg(feature = "text")]
        let batches = render_data
            .select_batches(selector, text_ranges)
            .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;
        #[cfg(not(feature = "text"))]
        let batches = render_data.select_batches(selector);

        let resources = self
            .resources
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;

        let item_ctx = ItemHashContext {
            resources,
            textures,
            has_custom_texture_bind_group,
            viewport: (width, height),
            scale_factor: scale,
            debug_mode,
            cursor_xy_bits: Some([
                frame_uniforms.cursor_x.to_bits(),
                frame_uniforms.cursor_y.to_bits(),
            ]),
            shader_time_bits: frame_uniforms.time.to_bits(),
            frame_number: self.frame_number,
        };

        #[cfg(feature = "text")]
        let glyph_atlas_gen = resources
            .text
            .glyph_atlas
            .as_ref()
            .map_or(0, |a| a.with(|atlas| atlas.generation()));
        #[cfg(feature = "text")]
        let color_atlas_gen = resources
            .text
            .color_glyph_atlas
            .as_ref()
            .map_or(0, |a| a.with(|atlas| atlas.generation()));
        #[cfg(feature = "text-sdf")]
        let sdf_atlas_gen = resources
            .text
            .sdf_atlas
            .as_ref()
            .map_or(0, |a| a.with(|atlas| atlas.generation()));

        for batch_ref in &batches {
            #[cfg(feature = "text")]
            let batch = batch_ref.batch;
            #[cfg(not(feature = "text"))]
            let batch = *batch_ref;

            match batch {
                RenderBatch::Quads { start, count } => {
                    let s = *start as usize;
                    let e = (s + *count as usize).min(render_data.sorted_quads.len());
                    for q in &render_data.sorted_quads[s..e] {
                        let item = logical_quad_painted_item(q, &item_ctx, None);
                        self.state.scene_damage.push_item(item);
                        if also_push_to_bg {
                            self.state.scene_damage.push_bg_item(item);
                        }
                    }
                }
                #[cfg(feature = "text")]
                RenderBatch::Text { .. } => {
                    let plane_3d = batch_ref.plane_3d;
                    if let Some((start, count)) = batch_ref.text_range {
                        let s = start as usize;
                        let e = (s + count as usize).min(self.state.text.scaled_text_buffer.len());
                        for inst in &self.state.text.scaled_text_buffer[s..e] {
                            let item = apply_plane_3d_to_glyph_item(
                                plain_glyph_painted_item(
                                    inst,
                                    glyph_atlas_gen,
                                    (width, height),
                                    debug_mode,
                                    None,
                                ),
                                inst.position(),
                                inst.size(),
                                inst.clip_rect(),
                                (width, height),
                                None,
                                plane_3d,
                            );
                            self.state.scene_damage.push_item(item);
                            if also_push_to_bg {
                                self.state.scene_damage.push_bg_item(item);
                            }
                        }
                    }
                    if let Some((start, count)) = batch_ref.styled_text_range {
                        let s = start as usize;
                        let e = (s + count as usize)
                            .min(self.state.text.scaled_styled_text_buffer.len());
                        for inst in &self.state.text.scaled_styled_text_buffer[s..e] {
                            let item = apply_plane_3d_to_glyph_item(
                                styled_glyph_painted_item(
                                    inst,
                                    resources.text.glyph_styles.as_ref(),
                                    glyph_atlas_gen,
                                    (width, height),
                                    debug_mode,
                                    None,
                                ),
                                inst.position(),
                                inst.size(),
                                inst.clip_rect(),
                                (width, height),
                                None,
                                plane_3d,
                            );
                            self.state.scene_damage.push_item(item);
                            if also_push_to_bg {
                                self.state.scene_damage.push_bg_item(item);
                            }
                        }
                    }
                    #[cfg(feature = "text-sdf")]
                    if let Some((start, count)) = batch_ref.sdf_range {
                        let s = start as usize;
                        let e =
                            (s + count as usize).min(self.state.text.scaled_sdf_text_buffer.len());
                        for inst in &self.state.text.scaled_sdf_text_buffer[s..e] {
                            let item = apply_plane_3d_to_glyph_item(
                                sdf_glyph_painted_item(
                                    inst,
                                    resources.text.glyph_styles.as_ref(),
                                    sdf_atlas_gen,
                                    (width, height),
                                    debug_mode,
                                    None,
                                ),
                                inst.position(),
                                inst.size(),
                                inst.clip_rect(),
                                (width, height),
                                None,
                                plane_3d,
                            );
                            self.state.scene_damage.push_item(item);
                            if also_push_to_bg {
                                self.state.scene_damage.push_bg_item(item);
                            }
                        }
                    }
                    if let Some((start, count)) = batch_ref.color_text_range {
                        let s = start as usize;
                        let e = (s + count as usize)
                            .min(self.state.text.scaled_color_text_buffer.len());
                        for inst in &self.state.text.scaled_color_text_buffer[s..e] {
                            let item = apply_plane_3d_to_glyph_item(
                                crate::compositor::damage::color_glyph_painted_item(
                                    inst,
                                    color_atlas_gen,
                                    (width, height),
                                    debug_mode,
                                    None,
                                ),
                                inst.position(),
                                inst.size(),
                                inst.clip_rect(),
                                (width, height),
                                None,
                                plane_3d,
                            );
                            self.state.scene_damage.push_item(item);
                            if also_push_to_bg {
                                self.state.scene_damage.push_bg_item(item);
                            }
                        }
                    }
                }
                #[cfg(feature = "text")]
                RenderBatch::VibrantText { config, .. } => {
                    let plane_3d = batch_ref.plane_3d;
                    if let Some((start, count)) = batch_ref.vibrant_range {
                        let s = start as usize;
                        let e = (s + count as usize)
                            .min(self.state.text.scaled_vibrant_text_buffer.len());
                        for inst in &self.state.text.scaled_vibrant_text_buffer[s..e] {
                            let item = apply_plane_3d_to_glyph_item(
                                vibrant_glyph_painted_item(
                                    inst,
                                    config,
                                    glyph_atlas_gen,
                                    (width, height),
                                    debug_mode,
                                    None,
                                ),
                                inst.position(),
                                inst.size(),
                                inst.clip_rect(),
                                (width, height),
                                None,
                                plane_3d,
                            );
                            self.state.scene_damage.push_item(item);
                            if also_push_to_bg {
                                self.state.scene_damage.push_bg_item(item);
                            }
                        }
                    }
                    if let Some((start, count)) = batch_ref.color_text_range {
                        let s = start as usize;
                        let e = (s + count as usize)
                            .min(self.state.text.scaled_color_text_buffer.len());
                        for inst in &self.state.text.scaled_color_text_buffer[s..e] {
                            let item = apply_plane_3d_to_glyph_item(
                                crate::compositor::damage::color_glyph_painted_item(
                                    inst,
                                    color_atlas_gen,
                                    (width, height),
                                    debug_mode,
                                    None,
                                ),
                                inst.position(),
                                inst.size(),
                                inst.clip_rect(),
                                (width, height),
                                None,
                                plane_3d,
                            );
                            self.state.scene_damage.push_item(item);
                            if also_push_to_bg {
                                self.state.scene_damage.push_bg_item(item);
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

fn uv_rect_to_physical_damage(uv: [f32; 4], width: u32, height: u32) -> DamageRegion {
    let vw = width as f32;
    let vh = height as f32;
    DamageRegion::from_f32_bounds(
        uv[0] * vw,
        uv[1] * vh,
        (uv[0] + uv[2]) * vw,
        (uv[1] + uv[3]) * vh,
    )
    .clamp(width, height)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{Color, Quad};
    use crate::backend::headless::{HeadlessConfig, HeadlessContext};
    use crate::compositor::config::BackdropConfig;
    use crate::compositor::state::BlurCacheEntry;

    #[test]
    fn uv_rect_to_physical_damage_maps_and_clamps() {
        let r = uv_rect_to_physical_damage([0.25, 0.5, 0.5, 0.25], 200, 100);
        assert_eq!(r, DamageRegion::new(50, 50, 100, 25));

        // Overshooting UVs clamp cleanly to viewport bounds.
        let clamped = uv_rect_to_physical_damage([-0.1, 0.8, 1.5, 0.5], 200, 100);
        assert_eq!(clamped, DamageRegion::new(0, 80, 200, 20));
    }

    #[test]
    fn region_physical_geometry_scales_and_pads_displacement() {
        let cfg = BackdropConfig {
            displacement_shape: 0,
            displacement_strength: 0.0,
            ..Default::default()
        };
        let mut region = BackdropRegion::new(10.0, 20.0, 50.0, 30.0, cfg);
        region.corner_radii = [4.0, 6.0, 8.0, 10.0];

        let (phys, scissor, radii) =
            super::super::backdrop_subpass::region_physical_bounds(&region, 2.0, 400, 300);
        assert_eq!(phys, [20, 40, 100, 60]);
        assert_eq!(scissor, phys);
        assert_eq!(radii, [8.0, 12.0, 16.0, 20.0]);

        // Displacement pulls source UVs inside the region (handled by capture
        // padding in `ExpandedRect::for_backdrop`), so the composite scissor
        // stays bounded by `phys_rect`, clamped to the source dimensions.
        let disp_cfg = BackdropConfig {
            displacement_shape: 1,
            displacement_strength: 12.0,
            ..Default::default()
        };
        let disp_region = BackdropRegion::new(2.0, 2.0, 40.0, 40.0, disp_cfg);
        let (phys2, scissor2, _) =
            super::super::backdrop_subpass::region_physical_bounds(&disp_region, 2.0, 400, 300);
        assert_eq!(phys2, [4, 4, 80, 80]);
        assert_eq!(
            scissor2, phys2,
            "displacement must not expand composite scissor beyond phys_rect"
        );

        let overhanging = BackdropRegion::new(180.0, 130.0, 40.0, 40.0, disp_cfg);
        let (phys3, scissor3, _) =
            super::super::backdrop_subpass::region_physical_bounds(&overhanging, 2.0, 400, 300);
        assert_eq!(phys3, [360, 260, 80, 80]);
        assert_eq!(scissor3, [360, 260, 40, 40]);
    }

    #[test]
    fn compute_simple_frame_damage_explicit_and_automatic_paths() {
        let mut ctx = pollster::block_on(HeadlessContext::new(
            HeadlessConfig::new(200, 160).software(),
        ))
        .expect("headless context");
        let uniforms = SdfFrameUniforms::new([200.0, 160.0], 0.0, None);
        #[cfg(feature = "text")]
        let empty_text = HashMap::new();

        let q1 = Quad::new()
            .at(20.0, 20.0)
            .size(30.0, 20.0)
            .background(Color::RED)
            .to_instance(ctx.compositor_mut());
        let q2 = Quad::new()
            .at(40.0, 20.0)
            .size(30.0, 20.0)
            .background(Color::RED)
            .to_instance(ctx.compositor_mut());

        let data1 = SortedRenderData::from_quads(&[q1]);
        let data2 = SortedRenderData::from_quads(&[q2]);

        let comp = ctx.compositor_mut();

        // Explicit damage while persistent scene is invalid -> forced full redraw.
        let small = DamageRegion::new(5, 5, 10, 10);
        let d_uninit = comp
            .compute_simple_frame_damage(
                Some(&small),
                wgpu::Color::BLACK,
                &uniforms,
                false,
                None,
                &data1,
                #[cfg(feature = "text")]
                &empty_text,
            )
            .expect("explicit uninit");
        assert!(d_uninit.is_full_viewport(200, 160));

        // Once persistent scene is valid, explicit damage passes through directly.
        comp.state.scene_damage.mark_persistent_scene_valid();
        let d_exp = comp
            .compute_simple_frame_damage(
                Some(&small),
                wgpu::Color::BLACK,
                &uniforms,
                false,
                None,
                &data1,
                #[cfg(feature = "text")]
                &empty_text,
            )
            .expect("explicit valid");
        assert_eq!(d_exp.0, small);

        // Automatic Frame 1 after explicit frame -> full redraw.
        let d_auto1 = comp
            .compute_simple_frame_damage(
                None,
                wgpu::Color::BLACK,
                &uniforms,
                false,
                None,
                &data1,
                #[cfg(feature = "text")]
                &empty_text,
            )
            .expect("auto 1");
        assert!(d_auto1.is_full_viewport(200, 160));

        // Automatic Frame 2 with identical quad -> clean (empty damage).
        let d_auto2 = comp
            .compute_simple_frame_damage(
                None,
                wgpu::Color::BLACK,
                &uniforms,
                false,
                None,
                &data1,
                #[cfg(feature = "text")]
                &empty_text,
            )
            .expect("auto 2");
        assert!(d_auto2.is_empty());

        // Automatic Frame 3 with moved quad -> union of old [18..52, 18..42] and new [38..72, 18..42].
        let d_auto3 = comp
            .compute_simple_frame_damage(
                None,
                wgpu::Color::BLACK,
                &uniforms,
                false,
                None,
                &data2,
                #[cfg(feature = "text")]
                &empty_text,
            )
            .expect("auto 3");
        assert_eq!(d_auto3.0, DamageRegion::new(18, 18, 54, 24));
    }

    #[test]
    fn compute_backdrop_frame_damage_blur_cache_hit_miss_and_caustic_expansion() {
        let mut ctx = pollster::block_on(HeadlessContext::new(
            HeadlessConfig::new(200, 200).software(),
        ))
        .expect("headless context");
        let uniforms = SdfFrameUniforms::new([200.0, 200.0], 0.0, None);
        #[cfg(feature = "text")]
        let empty_text = HashMap::new();

        let bg = Quad::new()
            .at(0.0, 0.0)
            .size(200.0, 200.0)
            .background(Color::BLUE)
            .to_instance(ctx.compositor_mut());
        let data = SortedRenderData::from_quads(&[bg]);

        let cfg = BackdropConfig {
            blur_radius: 4.0,
            ..Default::default()
        };
        let region = BackdropRegion::new(100.0, 100.0, 40.0, 40.0, cfg);
        let expanded =
            ExpandedRect::for_backdrop([100.0, 100.0, 40.0, 40.0], &region.config, (200.0, 200.0));
        let source_uv = expanded.source_uv_rect((200.0, 200.0));
        let placed = PlacedRegion {
            dest_rect: [0.0, 0.0, 64.0, 64.0],
            texel_scale: 1.0,
            uv_offset: [0.0, 0.0],
            uv_scale: [1.0, 1.0],
        };

        let comp = ctx.compositor_mut();
        comp.state.scene_damage.mark_persistent_scene_valid();
        comp.state
            .scene_damage
            .mark_persistent_backdrop_scene_valid();
        comp.state.blur_cache.insert(
            0,
            BlurCacheEntry {
                result_in_a: true,
                algorithm: region.config.algorithm,
                radius: region.config.blur_radius,
                filter_space: region.config.filter_space,
                source_rect: source_uv,
                dest_rect: placed.dest_rect,
                progressive: None,
                texel_scale: placed.texel_scale,
                source_is_scene: false,
                scene_item_cut: 0,
                generation: 1,
            },
        );

        // 1. Disjoint explicit damage -> cache HIT, scn_dmg equals explicit damage.
        let disjoint = DamageRegion::new(0, 0, 20, 20);
        let (out_hit, scn_hit, cached_hit) = comp
            .compute_backdrop_frame_damage(
                Some(&disjoint),
                wgpu::Color::BLACK,
                &uniforms,
                0.0,
                false,
                None,
                &data,
                #[cfg(feature = "text")]
                &empty_text,
                std::slice::from_ref(&region),
                std::slice::from_ref(&expanded),
                std::slice::from_ref(&placed),
                &[],
                false,
            )
            .expect("explicit hit");
        assert!(cached_hit.contains(&0));
        assert_eq!(out_hit.0, disjoint);
        assert_eq!(scn_hit.0, disjoint);

        // 2. Caustic shadows expand scn_dmg by CAUSTIC_SHADOW_SAMPLE_RADIUS_PX around out_dmg.
        let (out_caustic, scn_caustic, cached_caustic) = comp
            .compute_backdrop_frame_damage(
                Some(&disjoint),
                wgpu::Color::BLACK,
                &uniforms,
                0.0,
                false,
                None,
                &data,
                #[cfg(feature = "text")]
                &empty_text,
                std::slice::from_ref(&region),
                std::slice::from_ref(&expanded),
                std::slice::from_ref(&placed),
                &[],
                true,
            )
            .expect("explicit caustic");
        assert!(cached_caustic.contains(&0));
        assert_eq!(out_caustic.0, disjoint);
        assert_eq!(
            scn_caustic.0,
            disjoint
                .expand(CAUSTIC_SHADOW_SAMPLE_RADIUS_PX)
                .clamp(200, 200)
        );

        // 3. Explicit damage overlapping source_uv -> cache MISS, scn_dmg includes capture_phys
        //    and out_dmg includes the backdrop composite rect [100..140, 100..140].
        let overlapping = DamageRegion::new(110, 110, 10, 10);
        let (out_miss, scn_miss, cached_miss) = comp
            .compute_backdrop_frame_damage(
                Some(&overlapping),
                wgpu::Color::BLACK,
                &uniforms,
                0.0,
                false,
                None,
                &data,
                #[cfg(feature = "text")]
                &empty_text,
                std::slice::from_ref(&region),
                std::slice::from_ref(&expanded),
                std::slice::from_ref(&placed),
                &[],
                false,
            )
            .expect("explicit miss");
        assert!(cached_miss.is_empty());
        let expected_capture = uv_rect_to_physical_damage(source_uv, 200, 200);
        assert_eq!(
            scn_miss.0,
            overlapping.union(&expected_capture).clamp(200, 200)
        );
        assert_eq!(out_miss.0, DamageRegion::new(100, 100, 40, 40));
    }

    #[test]
    fn compute_simple_frame_damage_past_auto_limit_forces_full_redraw_and_recovers() {
        let mut ctx = pollster::block_on(HeadlessContext::new(
            HeadlessConfig::new(200, 160).software(),
        ))
        .expect("headless context");
        let uniforms = SdfFrameUniforms::new([200.0, 160.0], 0.0, None);
        #[cfg(feature = "text")]
        let empty_text = HashMap::new();

        let over = AUTO_DAMAGE_MAX_QUADS + 1;
        let many: Vec<QuadInstance> = (0..over)
            .map(|i| {
                QuadInstance::new()
                    .at((i % 200) as f32, (i / 200) as f32)
                    .size(2.0, 2.0)
                    .color(Color::RED)
            })
            .collect();
        let data_many = SortedRenderData::from_quads(&many);
        let data_one = SortedRenderData::from_quads(&many[..1]);

        let comp = ctx.compositor_mut();
        comp.state.scene_damage.mark_persistent_scene_valid();

        // Past AUTO_DAMAGE_MAX_QUADS, identical automatic frames skip per-item
        // hashing and return a full-viewport redraw.
        for _ in 0..2 {
            let dmg = comp
                .compute_simple_frame_damage(
                    None,
                    wgpu::Color::BLACK,
                    &uniforms,
                    false,
                    None,
                    &data_many,
                    #[cfg(feature = "text")]
                    &empty_text,
                )
                .expect("over-limit auto damage");
            assert!(dmg.is_full_viewport(200, 160));
            assert!(comp.state.scene_damage.stats().full_redraw);
        }

        // Caller-supplied explicit damage still passes through past the limit.
        let explicit = DamageRegion::new(10, 10, 20, 20);
        let d_exp = comp
            .compute_simple_frame_damage(
                Some(&explicit),
                wgpu::Color::BLACK,
                &uniforms,
                false,
                None,
                &data_many,
                #[cfg(feature = "text")]
                &empty_text,
            )
            .expect("explicit damage past limit");
        assert_eq!(d_exp.0, explicit);

        // Dropping back below the limit cleanly restarts automatic diffing:
        // first frame redraws in full, second identical frame is clean.
        let d_seed = comp
            .compute_simple_frame_damage(
                None,
                wgpu::Color::BLACK,
                &uniforms,
                false,
                None,
                &data_one,
                #[cfg(feature = "text")]
                &empty_text,
            )
            .expect("seed small scene");
        assert!(d_seed.is_full_viewport(200, 160));

        let d_clean = comp
            .compute_simple_frame_damage(
                None,
                wgpu::Color::BLACK,
                &uniforms,
                false,
                None,
                &data_one,
                #[cfg(feature = "text")]
                &empty_text,
            )
            .expect("clean small scene");
        assert!(d_clean.is_empty());
    }
}
