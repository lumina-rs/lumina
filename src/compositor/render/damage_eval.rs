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
    plain_glyph_painted_item, styled_glyph_painted_item, vibrant_glyph_painted_item,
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

impl Compositor {
    pub(crate) fn scene_frame_globals(
        &self,
        clear_color: wgpu::Color,
        clipped_path: bool,
    ) -> SceneFrameGlobals {
        #[cfg(feature = "text")]
        let text_blend_space = self.state.text_blend_space;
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
                let (_, comp_scissor, _) = region_physical_geometry(region, scale, width, height);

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
                region_physical_geometry(region, scale, width, height);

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
                (st, vc, region.rotation.to_bits(), blur_gen).hash(&mut h);
                hash_f32_slice(&mut h, &source_uv);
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
        let glyph_atlas_gen = resources.glyph_atlas.as_ref().map_or(0, |a| a.generation());
        #[cfg(feature = "text")]
        let color_atlas_gen = resources
            .color_glyph_atlas
            .as_ref()
            .map_or(0, |a| a.generation());
        #[cfg(feature = "text-sdf")]
        let sdf_atlas_gen = resources.sdf_atlas.as_ref().map_or(0, |a| a.generation());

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
                    if let Some((start, count)) = batch_ref.text_range {
                        let s = start as usize;
                        let e = (s + count as usize).min(self.state.scaled_text_buffer.len());
                        for inst in &self.state.scaled_text_buffer[s..e] {
                            let item = plain_glyph_painted_item(
                                inst,
                                glyph_atlas_gen,
                                (width, height),
                                debug_mode,
                                None,
                            );
                            self.state.scene_damage.push_item(item);
                            if also_push_to_bg {
                                self.state.scene_damage.push_bg_item(item);
                            }
                        }
                    }
                    if let Some((start, count)) = batch_ref.styled_text_range {
                        let s = start as usize;
                        let e =
                            (s + count as usize).min(self.state.scaled_styled_text_buffer.len());
                        for inst in &self.state.scaled_styled_text_buffer[s..e] {
                            let item = styled_glyph_painted_item(
                                inst,
                                resources.glyph_styles.as_ref(),
                                glyph_atlas_gen,
                                (width, height),
                                debug_mode,
                                None,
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
                        let e = (s + count as usize).min(self.state.scaled_sdf_text_buffer.len());
                        for inst in &self.state.scaled_sdf_text_buffer[s..e] {
                            let item = sdf_glyph_painted_item(
                                inst,
                                resources.glyph_styles.as_ref(),
                                sdf_atlas_gen,
                                (width, height),
                                debug_mode,
                                None,
                            );
                            self.state.scene_damage.push_item(item);
                            if also_push_to_bg {
                                self.state.scene_damage.push_bg_item(item);
                            }
                        }
                    }
                    if let Some((start, count)) = batch_ref.color_text_range {
                        let s = start as usize;
                        let e = (s + count as usize).min(self.state.scaled_color_text_buffer.len());
                        for inst in &self.state.scaled_color_text_buffer[s..e] {
                            let item = crate::compositor::damage::color_glyph_painted_item(
                                inst,
                                color_atlas_gen,
                                (width, height),
                                debug_mode,
                                None,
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
                    if let Some((start, count)) = batch_ref.vibrant_range {
                        let s = start as usize;
                        let e =
                            (s + count as usize).min(self.state.scaled_vibrant_text_buffer.len());
                        for inst in &self.state.scaled_vibrant_text_buffer[s..e] {
                            let item = vibrant_glyph_painted_item(
                                inst,
                                config,
                                glyph_atlas_gen,
                                (width, height),
                                debug_mode,
                                None,
                            );
                            self.state.scene_damage.push_item(item);
                            if also_push_to_bg {
                                self.state.scene_damage.push_bg_item(item);
                            }
                        }
                    }
                    if let Some((start, count)) = batch_ref.color_text_range {
                        let s = start as usize;
                        let e = (s + count as usize).min(self.state.scaled_color_text_buffer.len());
                        for inst in &self.state.scaled_color_text_buffer[s..e] {
                            let item = crate::compositor::damage::color_glyph_painted_item(
                                inst,
                                color_atlas_gen,
                                (width, height),
                                debug_mode,
                                None,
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

fn region_physical_geometry(
    region: &BackdropRegion,
    scale: f32,
    width: u32,
    height: u32,
) -> ([u32; 4], [u32; 4], [f32; 4]) {
    let (rx, ry, rw, rh) = region.aabb();
    let phys_reg =
        DamageRegion::from_f32_bounds(rx * scale, ry * scale, (rx + rw) * scale, (ry + rh) * scale);
    let phys_rect = [phys_reg.x, phys_reg.y, phys_reg.width, phys_reg.height];
    let scissor_rect = if let Some(pad_logical) = region.config.displacement_padding(rw, rh) {
        let pad = pad_logical * scale;
        let sc = DamageRegion::from_f32_bounds(
            rx * scale - pad,
            ry * scale - pad,
            (rx + rw) * scale + pad,
            (ry + rh) * scale + pad,
        )
        .clamp(width, height);
        [sc.x, sc.y, sc.width, sc.height]
    } else {
        phys_rect
    };
    let radii = [
        region.corner_radii[0] * scale,
        region.corner_radii[1] * scale,
        region.corner_radii[2] * scale,
        region.corner_radii[3] * scale,
    ];
    (phys_rect, scissor_rect, radii)
}
