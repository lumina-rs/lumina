//! Unified glyph-lane render pass encoder.
//!
//! All five glyph pipelines (plain, color, styled, scalable SDF, and vibrant)
//! share one render-pass setup across the main, feedback, clipped, RTT, and
//! direct text render paths so blend-space, SDF range, glyph contrast, scissor
//! clamping, and timestamp wiring never drift apart.

use std::ops::Range;

use crate::api::text_content::VibrantTextConfig;
use crate::backend::BlendSpace;
use crate::backend::buffers::{GlyphLayer, NO_CLIP, StyledTextInstance};
use crate::backend::glyph_style_buffer::GlyphStyleBuffer;
use crate::backend::pipelines::{ShadowCompositeUniforms, TextUniforms, VibrantTextUniforms};
use crate::compositor::compositor::GlyphSource;
use crate::compositor::damage::physical_glyph_bounds;
use crate::compositor::error::CompositorError;
use crate::compositor::resources::CompositorResources;
use crate::engine::DamageRegion;
use crate::math::transform3d::PlaneTransform3D;

/// Where a plain-glyph pass reads its atlas and vertex-instance buffer.
pub(crate) enum PlainGlyphSource<'a> {
    /// Main per-frame text instance buffer + internal grayscale atlas.
    Frame,
    /// Transformed-tree RTT text instance buffer + internal grayscale atlas.
    TransformedTree,
    /// Extra text instance buffer (e.g. IME preedit) + internal grayscale atlas.
    Extra,
    /// Caller-supplied atlas view and raw instance buffer (`Compositor::render_text`).
    External {
        atlas_view: &'a wgpu::TextureView,
        buffer: &'a wgpu::Buffer,
    },
}

/// Which glyph pipeline and buffer a pass draws through.
pub(crate) enum GlyphDrawKind<'a> {
    /// Grayscale raster glyphs in a single color.
    Plain { source: PlainGlyphSource<'a> },
    /// RGBA color glyphs (emoji, COLR, CBDT/sbix).
    Color { source: GlyphSource },
    /// Raster glyphs with shadows and/or outlines.
    Styled { source: GlyphSource },
    /// Resolution-independent MTSDF glyphs.
    #[cfg(feature = "text-sdf")]
    Scalable { source: GlyphSource },
    /// Backdrop-adaptive vibrant glyphs. Caller must have populated
    /// `resources.text.vibrant_backdrop` first and passed its `backdrop_scale`.
    Vibrant {
        source: GlyphSource,
        config: &'a VibrantTextConfig,
        backdrop_scale: [f32; 2],
    },
}

/// Parameters for encoding one glyph render pass.
pub(crate) struct GlyphPassSpec<'a> {
    pub(crate) label: &'static str,
    pub(crate) target: &'a wgpu::TextureView,
    pub(crate) load_op: wgpu::LoadOp<wgpu::Color>,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) viewport_offset: [f32; 2],
    pub(crate) explicit_viewport: bool,
    pub(crate) scissor_rect: Option<[u32; 4]>,
    pub(crate) instances: Range<u32>,
    pub(crate) plane_3d: Option<PlaneTransform3D>,
    pub(crate) kind: GlyphDrawKind<'a>,
}

/// Encodes one glyph render pass into `encoder` according to `spec`.
pub(crate) fn draw_glyph_pass(
    resources: &CompositorResources,
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    spec: GlyphPassSpec<'_>,
    timestamp_writes: Option<wgpu::RenderPassTimestampWrites<'_>>,
) -> Result<(), CompositorError> {
    draw_glyph_pass_stenciled(resources, device, encoder, spec, None, timestamp_writes)
}

/// Encodes one glyph render pass into `encoder`, optionally testing against a
/// populated `Stencil8` attachment (`stencil == reference`) for `clip_shape`
/// clipped text.
pub(crate) fn draw_glyph_pass_stenciled(
    resources: &CompositorResources,
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    spec: GlyphPassSpec<'_>,
    stencil: Option<(&crate::backend::render_targets::DepthStencilBuffer, u32)>,
    timestamp_writes: Option<wgpu::RenderPassTimestampWrites<'_>>,
) -> Result<(), CompositorError> {
    if spec.instances.is_empty() {
        return Ok(());
    }

    let clamped_scissor = match spec.scissor_rect {
        Some([x, y, sw, sh]) => {
            match crate::compositor::clamp_scissor_rect(x, y, sw, sh, spec.width, spec.height) {
                Some(sc) => Some(sc),
                None => return Ok(()),
            }
        }
        None => None,
    };

    let viewport = [spec.width as f32, spec.height as f32];
    let blend_space = BlendSpace::of_format(resources.sdf_pipeline.surface_format());
    let plane_3d = spec.plane_3d.unwrap_or(PlaneTransform3D::IDENTITY);

    match spec.kind {
        GlyphDrawKind::Plain { source } => {
            let pipeline = resources
                .text_pipeline
                .as_ref()
                .ok_or(CompositorError::TextPipelineNotInitialized)?;
            let owned_view: Option<wgpu::TextureView>;
            let (atlas_view, raw_buffer, tracked_buffer) = match source {
                PlainGlyphSource::External { atlas_view, buffer } => {
                    (atlas_view, Some(buffer), None)
                }
                PlainGlyphSource::Frame => {
                    owned_view = Some(
                        resources
                            .text
                            .glyph_atlas
                            .as_ref()
                            .ok_or(CompositorError::TextNotEnabled)?
                            .texture_view_cloned(),
                    );
                    (
                        owned_view.as_ref().ok_or(CompositorError::TextNotEnabled)?,
                        None,
                        Some(
                            resources
                                .text
                                .text_instance_buffer
                                .as_ref()
                                .ok_or(CompositorError::TextNotEnabled)?,
                        ),
                    )
                }
                PlainGlyphSource::TransformedTree => {
                    owned_view = Some(
                        resources
                            .text
                            .glyph_atlas
                            .as_ref()
                            .ok_or(CompositorError::TextNotEnabled)?
                            .texture_view_cloned(),
                    );
                    (
                        owned_view.as_ref().ok_or(CompositorError::TextNotEnabled)?,
                        None,
                        Some(
                            resources
                                .text
                                .rtt_text_instance_buffer
                                .as_ref()
                                .ok_or(CompositorError::TextNotEnabled)?,
                        ),
                    )
                }
                PlainGlyphSource::Extra => {
                    owned_view = Some(
                        resources
                            .text
                            .glyph_atlas
                            .as_ref()
                            .ok_or(CompositorError::TextNotEnabled)?
                            .texture_view_cloned(),
                    );
                    (
                        owned_view.as_ref().ok_or(CompositorError::TextNotEnabled)?,
                        None,
                        Some(
                            resources
                                .text
                                .extra_text_instance_buffer
                                .as_ref()
                                .ok_or(CompositorError::TextNotEnabled)?,
                        ),
                    )
                }
            };
            let uniforms = TextUniforms::new(viewport, spec.viewport_offset)
                .with_blend_space(blend_space)
                .with_glyph_contrast(resources.text.glyph_contrast);
            let uniform_bg = pipeline.create_uniform_bind_group_3d(device, &uniforms, &plane_3d);
            let atlas_bg = pipeline.atlas_bind_group(device, atlas_view);

            let mut pass = begin_glyph_pass(
                encoder,
                spec.target,
                spec.label,
                spec.load_op,
                viewport,
                spec.explicit_viewport,
                clamped_scissor,
                stencil.map(|(ds, _)| ds),
                timestamp_writes,
            );
            if let Some((_, reference)) = stencil {
                pass.set_pipeline(pipeline.stencil_pipeline(device));
                pass.set_stencil_reference(reference);
            } else {
                pass.set_pipeline(pipeline.pipeline());
            }
            pass.set_bind_group(0, &uniform_bg, &[]);
            pass.set_bind_group(1, &atlas_bg, &[]);
            pass.set_vertex_buffer(0, pipeline.vertex_buffer().slice(..));
            if let Some(buffer) = tracked_buffer {
                buffer.draw(&mut pass, spec.instances);
            } else if let Some(buffer) = raw_buffer {
                pass.set_vertex_buffer(1, buffer.slice(..));
                pass.draw(0..6, spec.instances);
            }
        }
        GlyphDrawKind::Color { source } => {
            let pipeline = resources
                .color_text_pipeline
                .as_ref()
                .ok_or(CompositorError::TextPipelineNotInitialized)?;
            let atlas = resources
                .text
                .color_glyph_atlas
                .as_ref()
                .ok_or(CompositorError::TextNotEnabled)?;
            let Some(atlas_view) = atlas.texture_view_cloned() else {
                return Ok(());
            };
            let buffer = match source {
                GlyphSource::Frame => resources.text.color_text_instance_buffer.as_ref(),
                GlyphSource::TransformedTree => resources.text.rtt_text_instance_buffer.as_ref(),
            }
            .ok_or(CompositorError::TextNotEnabled)?;

            let uniforms =
                TextUniforms::new(viewport, spec.viewport_offset).with_blend_space(blend_space);
            let uniform_bg = pipeline.create_uniform_bind_group_3d(device, &uniforms, &plane_3d);
            let atlas_bg = pipeline.atlas_bind_group(device, &atlas_view);

            let mut pass = begin_glyph_pass(
                encoder,
                spec.target,
                spec.label,
                spec.load_op,
                viewport,
                spec.explicit_viewport,
                clamped_scissor,
                stencil.map(|(ds, _)| ds),
                timestamp_writes,
            );
            if let Some((_, reference)) = stencil {
                pass.set_pipeline(pipeline.stencil_pipeline(device));
                pass.set_stencil_reference(reference);
            } else {
                pass.set_pipeline(pipeline.pipeline());
            }
            pass.set_bind_group(0, &uniform_bg, &[]);
            pass.set_bind_group(1, &atlas_bg, &[]);
            pass.set_vertex_buffer(0, pipeline.vertex_buffer().slice(..));
            buffer.draw(&mut pass, spec.instances);
        }
        GlyphDrawKind::Styled { source } => {
            let pipeline = resources
                .styled_text_pipeline
                .as_ref()
                .ok_or(CompositorError::TextPipelineNotInitialized)?;
            let atlas = resources
                .text
                .glyph_atlas
                .as_ref()
                .ok_or(CompositorError::TextNotEnabled)?;
            let buffer = match source {
                GlyphSource::Frame => resources.text.styled_text_instance_buffer.as_ref(),
                GlyphSource::TransformedTree => {
                    resources.text.rtt_styled_text_instance_buffer.as_ref()
                }
            }
            .ok_or(CompositorError::TextNotEnabled)?;
            let glyph_styles = resources
                .text
                .glyph_styles
                .as_ref()
                .ok_or(CompositorError::TextNotEnabled)?;

            let cpu_instances = styled_instances_for_source(resources, source);
            // Multi-glyph blurred shadow R8Unorm RTT operates in 2D screen space;
            // under 3D projection draw directly so shadows project with their plane.
            let segments = if spec.plane_3d.is_some() {
                None
            } else {
                cpu_instances
                    .map(|slice| {
                        partition_styled_segments(slice, glyph_styles, spec.instances.clone())
                    })
                    .filter(|segs| {
                        segs.iter()
                            .any(|seg| matches!(seg, StyledSegment::BlurredShadow { .. }))
                    })
            };

            let atlas_view = atlas.texture_view_cloned();
            let atlas_bg = pipeline.atlas_bind_group(device, &atlas_view);
            let style_bg = pipeline.create_style_bind_group(device, glyph_styles.gpu_buffer());

            let Some(segments) = segments else {
                // Fast path: hard shadows, single-glyph shadows, outlines, and fills.
                let uniforms = TextUniforms::new(viewport, spec.viewport_offset)
                    .with_blend_space(blend_space)
                    .with_glyph_contrast(resources.text.glyph_contrast);
                let uniform_bg =
                    pipeline.create_uniform_bind_group_3d(device, &uniforms, &plane_3d);

                let mut pass = begin_glyph_pass(
                    encoder,
                    spec.target,
                    spec.label,
                    spec.load_op,
                    viewport,
                    spec.explicit_viewport,
                    clamped_scissor,
                    stencil.map(|(ds, _)| ds),
                    timestamp_writes,
                );
                if let Some((_, reference)) = stencil {
                    pass.set_pipeline(pipeline.stencil_pipeline(device));
                    pass.set_stencil_reference(reference);
                } else {
                    pass.set_pipeline(pipeline.pipeline());
                }
                pass.set_bind_group(0, &uniform_bg, &[]);
                pass.set_bind_group(1, &atlas_bg, &[]);
                pass.set_bind_group(2, &style_bg, &[]);
                pass.set_vertex_buffer(0, pipeline.vertex_buffer().slice(..));
                buffer.draw(&mut pass, spec.instances);
                return Ok(());
            };

            let cpu_slice = cpu_instances.unwrap_or(&[]);
            let direct_uniforms = TextUniforms::new(viewport, spec.viewport_offset)
                .with_blend_space(blend_space)
                .with_glyph_contrast(resources.text.glyph_contrast);
            let direct_uniform_bg = pipeline.create_uniform_bind_group(device, &direct_uniforms);
            let scissor_arr = clamped_scissor.map(|(x, y, w, h)| [x, y, w, h]);
            let mut target_load_op = spec.load_op;
            let mut ts_writes = timestamp_writes;

            for segment in segments {
                match segment {
                    StyledSegment::Direct(range) => {
                        let load_op = std::mem::replace(&mut target_load_op, wgpu::LoadOp::Load);
                        let mut pass = begin_glyph_pass(
                            encoder,
                            spec.target,
                            spec.label,
                            load_op,
                            viewport,
                            spec.explicit_viewport,
                            clamped_scissor,
                            stencil.map(|(ds, _)| ds),
                            ts_writes.take(),
                        );
                        if let Some((_, reference)) = stencil {
                            pass.set_pipeline(pipeline.stencil_pipeline(device));
                            pass.set_stencil_reference(reference);
                        } else {
                            pass.set_pipeline(pipeline.pipeline());
                        }
                        pass.set_bind_group(0, &direct_uniform_bg, &[]);
                        pass.set_bind_group(1, &atlas_bg, &[]);
                        pass.set_bind_group(2, &style_bg, &[]);
                        pass.set_vertex_buffer(0, pipeline.vertex_buffer().slice(..));
                        buffer.draw(&mut pass, range);
                    }
                    StyledSegment::BlurredShadow {
                        range,
                        shadow_color,
                    } => {
                        let bounds = shadow_run_rt_bounds(
                            &cpu_slice[range.start as usize..range.end as usize],
                            spec.viewport_offset,
                            (spec.width, spec.height),
                            scissor_arr,
                        );
                        if bounds.width == 0 || bounds.height == 0 {
                            continue;
                        }
                        let Ok((coverage_view, coverage_bg)) = pipeline
                            .acquire_shadow_coverage_target(device, bounds.width, bounds.height)
                        else {
                            // Past device max texture dimension — fall back to direct draw.
                            let load_op =
                                std::mem::replace(&mut target_load_op, wgpu::LoadOp::Load);
                            let mut pass = begin_glyph_pass(
                                encoder,
                                spec.target,
                                spec.label,
                                load_op,
                                viewport,
                                spec.explicit_viewport,
                                clamped_scissor,
                                stencil.map(|(ds, _)| ds),
                                ts_writes.take(),
                            );
                            if let Some((_, reference)) = stencil {
                                pass.set_pipeline(pipeline.stencil_pipeline(device));
                                pass.set_stencil_reference(reference);
                            } else {
                                pass.set_pipeline(pipeline.pipeline());
                            }
                            pass.set_bind_group(0, &direct_uniform_bg, &[]);
                            pass.set_bind_group(1, &atlas_bg, &[]);
                            pass.set_bind_group(2, &style_bg, &[]);
                            pass.set_vertex_buffer(0, pipeline.vertex_buffer().slice(..));
                            buffer.draw(&mut pass, range);
                            continue;
                        };

                        // Pass 1: accumulate blurred shadow coverages additively into R8Unorm.
                        let cov_viewport = [bounds.width as f32, bounds.height as f32];
                        let cov_offset = [
                            spec.viewport_offset[0] + bounds.x as f32,
                            spec.viewport_offset[1] + bounds.y as f32,
                        ];
                        let cov_uniforms = TextUniforms::new(cov_viewport, cov_offset);
                        let cov_uniform_bg =
                            pipeline.create_uniform_bind_group(device, &cov_uniforms);
                        {
                            let mut pass = begin_glyph_pass(
                                encoder,
                                &coverage_view,
                                "Styled Text Shadow Coverage Pass",
                                wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                                cov_viewport,
                                true,
                                Some((0, 0, bounds.width, bounds.height)),
                                None,
                                None,
                            );
                            pass.set_pipeline(pipeline.shadow_coverage_pipeline());
                            pass.set_bind_group(0, &cov_uniform_bg, &[]);
                            pass.set_bind_group(1, &atlas_bg, &[]);
                            pass.set_bind_group(2, &style_bg, &[]);
                            pass.set_vertex_buffer(0, pipeline.vertex_buffer().slice(..));
                            buffer.draw(&mut pass, range);
                        }

                        // Pass 2: composite the run's shadow coverage once with shadow_color.
                        let comp_uniforms = ShadowCompositeUniforms::new(
                            [
                                bounds.x as f32,
                                bounds.y as f32,
                                bounds.width as f32,
                                bounds.height as f32,
                            ],
                            viewport,
                            cov_viewport,
                            shadow_color,
                            blend_space,
                        );
                        let comp_uniform_bg = pipeline
                            .create_shadow_composite_uniform_bind_group(device, &comp_uniforms);
                        let load_op = std::mem::replace(&mut target_load_op, wgpu::LoadOp::Load);
                        let mut pass = begin_glyph_pass(
                            encoder,
                            spec.target,
                            "Styled Text Shadow Composite Pass",
                            load_op,
                            viewport,
                            spec.explicit_viewport,
                            clamped_scissor,
                            stencil.map(|(ds, _)| ds),
                            ts_writes.take(),
                        );
                        if let Some((_, reference)) = stencil {
                            pass.set_pipeline(pipeline.shadow_composite_stencil_pipeline(device));
                            pass.set_stencil_reference(reference);
                        } else {
                            pass.set_pipeline(pipeline.shadow_composite_pipeline());
                        }
                        pass.set_bind_group(0, &comp_uniform_bg, &[]);
                        pass.set_bind_group(1, &coverage_bg, &[]);
                        pass.set_vertex_buffer(0, pipeline.vertex_buffer().slice(..));
                        pass.draw(0..6, 0..1);
                    }
                }
            }

            // Honour a Clear load_op even when every shadow segment was clipped off-screen.
            if matches!(target_load_op, wgpu::LoadOp::Clear(_)) {
                let _pass = begin_glyph_pass(
                    encoder,
                    spec.target,
                    spec.label,
                    target_load_op,
                    viewport,
                    spec.explicit_viewport,
                    clamped_scissor,
                    None,
                    ts_writes.take(),
                );
            }
        }
        #[cfg(feature = "text-sdf")]
        GlyphDrawKind::Scalable { source } => {
            let pipeline = resources
                .text
                .sdf_text_pipeline
                .as_ref()
                .ok_or(CompositorError::TextPipelineNotInitialized)?;
            let atlas = resources
                .text
                .sdf_atlas
                .as_ref()
                .ok_or(CompositorError::TextNotEnabled)?;
            let sdf_generator = resources
                .text
                .sdf_generator
                .as_ref()
                .ok_or(CompositorError::TextNotEnabled)?;
            let buffer = match source {
                GlyphSource::Frame => resources.text.sdf_text_instance_buffer.as_ref(),
                GlyphSource::TransformedTree => {
                    resources.text.rtt_sdf_text_instance_buffer.as_ref()
                }
            }
            .ok_or(CompositorError::TextNotEnabled)?;
            let glyph_styles = resources
                .text
                .glyph_styles
                .as_ref()
                .ok_or(CompositorError::TextNotEnabled)?;

            let (atlas_size, atlas_view) = atlas.size_and_view();
            let uniforms = crate::backend::pipelines::SdfTextUniforms::new(
                viewport,
                [atlas_size as f32, atlas_size as f32],
                sdf_generator.range(),
            )
            .with_blend_space(blend_space)
            .with_glyph_contrast(resources.text.glyph_contrast)
            .with_viewport_offset(spec.viewport_offset);
            let uniform_bg = pipeline.create_uniform_bind_group_3d(device, &uniforms, &plane_3d);
            let atlas_bg = pipeline.atlas_bind_group(device, &atlas_view);
            let style_bg = pipeline.create_style_bind_group(device, glyph_styles.gpu_buffer());

            let mut pass = begin_glyph_pass(
                encoder,
                spec.target,
                spec.label,
                spec.load_op,
                viewport,
                spec.explicit_viewport,
                clamped_scissor,
                stencil.map(|(ds, _)| ds),
                timestamp_writes,
            );
            if let Some((_, reference)) = stencil {
                pass.set_pipeline(pipeline.stencil_pipeline(device));
                pass.set_stencil_reference(reference);
            } else {
                pass.set_pipeline(pipeline.pipeline());
            }
            pass.set_bind_group(0, &uniform_bg, &[]);
            pass.set_bind_group(1, &atlas_bg, &[]);
            pass.set_bind_group(2, &style_bg, &[]);
            pass.set_vertex_buffer(0, pipeline.vertex_buffer().slice(..));
            buffer.draw(&mut pass, spec.instances);
        }
        GlyphDrawKind::Vibrant {
            source,
            config,
            backdrop_scale,
        } => {
            let pipeline = resources
                .vibrant_text_pipeline
                .as_ref()
                .ok_or(CompositorError::VibrantTextPipelineNotInitialized)?;
            let atlas = resources
                .text
                .glyph_atlas
                .as_ref()
                .ok_or(CompositorError::TextNotEnabled)?;
            let buffer = match source {
                GlyphSource::Frame => resources.text.vibrant_text_instance_buffer.as_ref(),
                GlyphSource::TransformedTree => resources.text.rtt_text_instance_buffer.as_ref(),
            }
            .ok_or(CompositorError::TextNotEnabled)?;
            let backdrop_view = &resources
                .text
                .vibrant_backdrop
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?
                .view;

            let uniforms = VibrantTextUniforms {
                viewport_size: viewport,
                backdrop_scale,
                primary_color: config.primary_color,
                secondary_color: config.secondary_color,
                vibrancy_params: [config.lum_min, config.lum_max, config.contrast_boost, 0.0],
                viewport_offset: spec.viewport_offset,
                _padding: [0.0, 0.0],
            };
            let uniform_bg = pipeline.create_uniform_bind_group_3d(device, &uniforms, &plane_3d);
            let atlas_view = atlas.texture_view_cloned();
            let atlas_bg = pipeline.atlas_bind_group(device, &atlas_view);
            let backdrop_bg = pipeline.backdrop_bind_group(device, backdrop_view);

            let mut pass = begin_glyph_pass(
                encoder,
                spec.target,
                spec.label,
                spec.load_op,
                viewport,
                spec.explicit_viewport,
                clamped_scissor,
                None,
                timestamp_writes,
            );
            pass.set_pipeline(pipeline.pipeline());
            pass.set_bind_group(0, &uniform_bg, &[]);
            pass.set_bind_group(1, &atlas_bg, &[]);
            pass.set_bind_group(2, &backdrop_bg, &[]);
            pass.set_vertex_buffer(0, pipeline.vertex_buffer_slice());
            buffer.draw(&mut pass, spec.instances);
        }
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn begin_glyph_pass<'e>(
    encoder: &'e mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    label: &'static str,
    load_op: wgpu::LoadOp<wgpu::Color>,
    viewport: [f32; 2],
    explicit_viewport: bool,
    clamped_scissor: Option<(u32, u32, u32, u32)>,
    stencil: Option<&crate::backend::render_targets::DepthStencilBuffer>,
    timestamp_writes: Option<wgpu::RenderPassTimestampWrites<'_>>,
) -> wgpu::RenderPass<'e> {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            resolve_target: None,
            ops: wgpu::Operations {
                load: load_op,
                store: wgpu::StoreOp::Store,
            },
            depth_slice: None,
        })],
        depth_stencil_attachment: stencil.map(|ds| ds.as_stencil_attachment(false)),
        timestamp_writes,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    if explicit_viewport {
        pass.set_viewport(0.0, 0.0, viewport[0], viewport[1], 0.0, 1.0);
    }
    if let Some((cx, cy, cw, ch)) = clamped_scissor {
        pass.set_scissor_rect(cx, cy, cw, ch);
    }
    pass
}

/// Pre-bound glyph run ready to encode into an existing `wgpu::RenderPass`,
/// enabling quads and trailing text in the same z-band to share one render
/// pass without a DRAM tile flush/reload round-trip.
pub(crate) struct PreparedGlyphDraw {
    pub(crate) lane: crate::compositor::clip_planning::GlyphLane,
    pub(crate) instances: Range<u32>,
    uniform_bg: wgpu::BindGroup,
    atlas_bg: wgpu::BindGroup,
    style_bg: Option<wgpu::BindGroup>,
    scissor: Option<(u32, u32, u32, u32)>,
}

/// Prepares bind groups and pipeline inputs for one `GlyphSource::Frame` run
/// so it can be encoded inside an already-open render pass.
#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare_frame_glyph_run(
    resources: &CompositorResources,
    device: &wgpu::Device,
    run: crate::compositor::clip_planning::GlyphRun,
    width: u32,
    height: u32,
    viewport_offset: [f32; 2],
    scissor_rect: Option<[u32; 4]>,
) -> Result<Option<PreparedGlyphDraw>, CompositorError> {
    use crate::compositor::clip_planning::GlyphLane;

    if run.count == 0 {
        return Ok(None);
    }
    let scissor = match scissor_rect {
        Some([x, y, sw, sh]) => {
            match crate::compositor::clamp_scissor_rect(x, y, sw, sh, width, height) {
                Some(sc) => Some(sc),
                None => return Ok(None),
            }
        }
        None => None,
    };

    let viewport = [width as f32, height as f32];
    let blend_space = BlendSpace::of_format(resources.sdf_pipeline.surface_format());
    let instances = run.start..run.start + run.count;
    let plane_3d = run.plane_3d.unwrap_or(PlaneTransform3D::IDENTITY);

    match run.lane {
        GlyphLane::Plain => {
            let pipeline = resources
                .text_pipeline
                .as_ref()
                .ok_or(CompositorError::TextPipelineNotInitialized)?;
            let atlas = resources
                .text
                .glyph_atlas
                .as_ref()
                .ok_or(CompositorError::TextNotEnabled)?;
            let _ = resources
                .text
                .text_instance_buffer
                .as_ref()
                .ok_or(CompositorError::TextNotEnabled)?;
            let uniforms = TextUniforms::new(viewport, viewport_offset)
                .with_blend_space(blend_space)
                .with_glyph_contrast(resources.text.glyph_contrast);
            let uniform_bg = pipeline.create_uniform_bind_group_3d(device, &uniforms, &plane_3d);
            let atlas_view = atlas.texture_view_cloned();
            let atlas_bg = pipeline.atlas_bind_group(device, &atlas_view);
            Ok(Some(PreparedGlyphDraw {
                lane: run.lane,
                instances,
                uniform_bg,
                atlas_bg,
                style_bg: None,
                scissor,
            }))
        }
        GlyphLane::Color => {
            let pipeline = resources
                .color_text_pipeline
                .as_ref()
                .ok_or(CompositorError::TextPipelineNotInitialized)?;
            let atlas = resources
                .text
                .color_glyph_atlas
                .as_ref()
                .ok_or(CompositorError::TextNotEnabled)?;
            let Some(atlas_view) = atlas.texture_view_cloned() else {
                return Ok(None);
            };
            let _ = resources
                .text
                .color_text_instance_buffer
                .as_ref()
                .ok_or(CompositorError::TextNotEnabled)?;
            let uniforms =
                TextUniforms::new(viewport, viewport_offset).with_blend_space(blend_space);
            let uniform_bg = pipeline.create_uniform_bind_group_3d(device, &uniforms, &plane_3d);
            let atlas_bg = pipeline.atlas_bind_group(device, &atlas_view);
            Ok(Some(PreparedGlyphDraw {
                lane: run.lane,
                instances,
                uniform_bg,
                atlas_bg,
                style_bg: None,
                scissor,
            }))
        }
        GlyphLane::Styled => {
            let pipeline = resources
                .styled_text_pipeline
                .as_ref()
                .ok_or(CompositorError::TextPipelineNotInitialized)?;
            let atlas = resources
                .text
                .glyph_atlas
                .as_ref()
                .ok_or(CompositorError::TextNotEnabled)?;
            let _ = resources
                .text
                .styled_text_instance_buffer
                .as_ref()
                .ok_or(CompositorError::TextNotEnabled)?;
            let glyph_styles = resources
                .text
                .glyph_styles
                .as_ref()
                .ok_or(CompositorError::TextNotEnabled)?;
            let uniforms = TextUniforms::new(viewport, viewport_offset)
                .with_blend_space(blend_space)
                .with_glyph_contrast(resources.text.glyph_contrast);
            let uniform_bg = pipeline.create_uniform_bind_group_3d(device, &uniforms, &plane_3d);
            let atlas_view = atlas.texture_view_cloned();
            let atlas_bg = pipeline.atlas_bind_group(device, &atlas_view);
            let style_bg = pipeline.create_style_bind_group(device, glyph_styles.gpu_buffer());
            Ok(Some(PreparedGlyphDraw {
                lane: run.lane,
                instances,
                uniform_bg,
                atlas_bg,
                style_bg: Some(style_bg),
                scissor,
            }))
        }
        #[cfg(feature = "text-sdf")]
        GlyphLane::Scalable => {
            let pipeline = resources
                .text
                .sdf_text_pipeline
                .as_ref()
                .ok_or(CompositorError::TextPipelineNotInitialized)?;
            let atlas = resources
                .text
                .sdf_atlas
                .as_ref()
                .ok_or(CompositorError::TextNotEnabled)?;
            let sdf_generator = resources
                .text
                .sdf_generator
                .as_ref()
                .ok_or(CompositorError::TextNotEnabled)?;
            let _ = resources
                .text
                .sdf_text_instance_buffer
                .as_ref()
                .ok_or(CompositorError::TextNotEnabled)?;
            let glyph_styles = resources
                .text
                .glyph_styles
                .as_ref()
                .ok_or(CompositorError::TextNotEnabled)?;
            let (atlas_size, atlas_view) = atlas.size_and_view();
            let uniforms = crate::backend::pipelines::SdfTextUniforms::new(
                viewport,
                [atlas_size as f32, atlas_size as f32],
                sdf_generator.range(),
            )
            .with_blend_space(blend_space)
            .with_glyph_contrast(resources.text.glyph_contrast)
            .with_viewport_offset(viewport_offset);
            let uniform_bg = pipeline.create_uniform_bind_group_3d(device, &uniforms, &plane_3d);
            let atlas_bg = pipeline.atlas_bind_group(device, &atlas_view);
            let style_bg = pipeline.create_style_bind_group(device, glyph_styles.gpu_buffer());
            Ok(Some(PreparedGlyphDraw {
                lane: run.lane,
                instances,
                uniform_bg,
                atlas_bg,
                style_bg: Some(style_bg),
                scissor,
            }))
        }
    }
}

/// Encodes a [`PreparedGlyphDraw`] into an already-open render pass.
pub(crate) fn encode_prepared_glyph_draw<'a>(
    pass: &mut wgpu::RenderPass<'a>,
    resources: &'a CompositorResources,
    prepared: &'a PreparedGlyphDraw,
    target_dims: (u32, u32),
) {
    use crate::compositor::clip_planning::GlyphLane;

    let (sx, sy, sw, sh) = prepared
        .scissor
        .unwrap_or((0, 0, target_dims.0, target_dims.1));
    pass.set_scissor_rect(sx, sy, sw, sh);

    match prepared.lane {
        GlyphLane::Plain => {
            if let (Some(pipeline), Some(buffer)) = (
                resources.text_pipeline.as_ref(),
                resources.text.text_instance_buffer.as_ref(),
            ) {
                pass.set_pipeline(pipeline.pipeline());
                pass.set_bind_group(0, &prepared.uniform_bg, &[]);
                pass.set_bind_group(1, &prepared.atlas_bg, &[]);
                pass.set_vertex_buffer(0, pipeline.vertex_buffer().slice(..));
                buffer.draw(pass, prepared.instances.clone());
            }
        }
        GlyphLane::Color => {
            if let (Some(pipeline), Some(buffer)) = (
                resources.color_text_pipeline.as_ref(),
                resources.text.color_text_instance_buffer.as_ref(),
            ) {
                pass.set_pipeline(pipeline.pipeline());
                pass.set_bind_group(0, &prepared.uniform_bg, &[]);
                pass.set_bind_group(1, &prepared.atlas_bg, &[]);
                pass.set_vertex_buffer(0, pipeline.vertex_buffer().slice(..));
                buffer.draw(pass, prepared.instances.clone());
            }
        }
        GlyphLane::Styled => {
            if let (Some(pipeline), Some(buffer), Some(style_bg)) = (
                resources.styled_text_pipeline.as_ref(),
                resources.text.styled_text_instance_buffer.as_ref(),
                prepared.style_bg.as_ref(),
            ) {
                pass.set_pipeline(pipeline.pipeline());
                pass.set_bind_group(0, &prepared.uniform_bg, &[]);
                pass.set_bind_group(1, &prepared.atlas_bg, &[]);
                pass.set_bind_group(2, style_bg, &[]);
                pass.set_vertex_buffer(0, pipeline.vertex_buffer().slice(..));
                buffer.draw(pass, prepared.instances.clone());
            }
        }
        #[cfg(feature = "text-sdf")]
        GlyphLane::Scalable => {
            if let (Some(pipeline), Some(buffer), Some(style_bg)) = (
                resources.text.sdf_text_pipeline.as_ref(),
                resources.text.sdf_text_instance_buffer.as_ref(),
                prepared.style_bg.as_ref(),
            ) {
                pass.set_pipeline(pipeline.pipeline());
                pass.set_bind_group(0, &prepared.uniform_bg, &[]);
                pass.set_bind_group(1, &prepared.atlas_bg, &[]);
                pass.set_bind_group(2, style_bg, &[]);
                pass.set_vertex_buffer(0, pipeline.vertex_buffer().slice(..));
                buffer.draw(pass, prepared.instances.clone());
            }
        }
    }
}

/// Minimum `shadow_blur` radius (in pixels) that `styled_text.wgsl::shadow_alpha`
/// treats as a blurred (32-tap) shadow rather than a hard shadow.
const BLURRED_SHADOW_MIN_RADIUS: f32 = 0.5;

#[derive(Debug, Clone, PartialEq)]
enum StyledSegment {
    /// Drawn directly into the destination target with `fs_main`.
    Direct(Range<u32>),
    /// Two or more consecutive blurred shadow glyphs sharing `shadow_color`,
    /// accumulated into an `R8Unorm` coverage target and composited once.
    BlurredShadow {
        range: Range<u32>,
        shadow_color: [f32; 4],
    },
}

fn styled_instances_for_source(
    resources: &CompositorResources,
    source: GlyphSource,
) -> Option<&[StyledTextInstance]> {
    match source {
        GlyphSource::Frame => resources
            .text
            .styled_text_instance_buffer
            .as_ref()
            .map(|buf| buf.cached_instances()),
        GlyphSource::TransformedTree => Some(resources.text.rtt_styled_instances.as_slice()),
    }
}

/// Returns `true` when `range` in `GlyphSource::Frame`'s styled text buffer
/// contains at least one multi-glyph blurred shadow group that needs the
/// per-run coverage target (preventing pass fusion with the preceding quads).
pub(crate) fn styled_run_has_multi_glyph_blurred_shadow(
    resources: &CompositorResources,
    range: Range<u32>,
) -> bool {
    let Some(instances) = styled_instances_for_source(resources, GlyphSource::Frame) else {
        return false;
    };
    let Some(glyph_styles) = resources.text.glyph_styles.as_ref() else {
        return false;
    };
    has_multi_glyph_blurred_shadow(instances, glyph_styles, range)
}

fn blurred_shadow_color_with(
    inst: &StyledTextInstance,
    style_at: &impl Fn(u32) -> Option<crate::backend::glyph_style_buffer::GlyphStyle>,
) -> Option<[f32; 4]> {
    if inst.layer() != GlyphLayer::Shadow as u32 {
        return None;
    }
    let style = style_at(inst.style())?;
    (style.shadow_blur >= BLURRED_SHADOW_MIN_RADIUS && style.shadow_color[3] > 0.0)
        .then_some(style.shadow_color)
}

fn has_multi_glyph_blurred_shadow(
    instances: &[StyledTextInstance],
    glyph_styles: &GlyphStyleBuffer,
    range: Range<u32>,
) -> bool {
    has_multi_glyph_blurred_shadow_with(instances, range, &|row| glyph_styles.get(row).copied())
}

fn has_multi_glyph_blurred_shadow_with(
    instances: &[StyledTextInstance],
    range: Range<u32>,
    style_at: &impl Fn(u32) -> Option<crate::backend::glyph_style_buffer::GlyphStyle>,
) -> bool {
    let start = range.start as usize;
    let end = (range.end as usize).min(instances.len());
    if start + 1 >= end {
        return false;
    }
    let mut prev_color: Option<[f32; 4]> = None;
    for inst in &instances[start..end] {
        let color = blurred_shadow_color_with(inst, style_at);
        if color.is_some() && color == prev_color {
            return true;
        }
        prev_color = color;
    }
    false
}

fn partition_styled_segments(
    instances: &[StyledTextInstance],
    glyph_styles: &GlyphStyleBuffer,
    range: Range<u32>,
) -> Vec<StyledSegment> {
    partition_styled_segments_with(instances, range, &|row| glyph_styles.get(row).copied())
}

fn partition_styled_segments_with(
    instances: &[StyledTextInstance],
    range: Range<u32>,
    style_at: &impl Fn(u32) -> Option<crate::backend::glyph_style_buffer::GlyphStyle>,
) -> Vec<StyledSegment> {
    let mut segments: Vec<StyledSegment> = Vec::new();
    let start = range.start as usize;
    let end = (range.end as usize).min(instances.len());
    if start >= end {
        return segments;
    }

    let push_direct = |segments: &mut Vec<StyledSegment>, a: u32, b: u32| {
        if a >= b {
            return;
        }
        if let Some(StyledSegment::Direct(prev)) = segments.last_mut()
            && prev.end == a
        {
            prev.end = b;
            return;
        }
        segments.push(StyledSegment::Direct(a..b));
    };

    let mut i = start;
    while i < end {
        if let Some(color) = blurred_shadow_color_with(&instances[i], style_at) {
            let group_start = i;
            i += 1;
            while i < end && blurred_shadow_color_with(&instances[i], style_at) == Some(color) {
                i += 1;
            }
            if i - group_start >= 2 {
                segments.push(StyledSegment::BlurredShadow {
                    range: group_start as u32..i as u32,
                    shadow_color: color,
                });
            } else {
                push_direct(&mut segments, group_start as u32, i as u32);
            }
        } else {
            let direct_start = i;
            i += 1;
            while i < end && blurred_shadow_color_with(&instances[i], style_at).is_none() {
                i += 1;
            }
            push_direct(&mut segments, direct_start as u32, i as u32);
        }
    }

    segments
}

/// Tight render-target pixel AABB of `instances`, transformed into render-target
/// coordinates by subtracting `viewport_offset` and intersected with the active
/// clip rects and scissor.
fn shadow_run_rt_bounds(
    instances: &[StyledTextInstance],
    viewport_offset: [f32; 2],
    viewport: (u32, u32),
    extra_scissor: Option<[u32; 4]>,
) -> DamageRegion {
    let mut min_x = u32::MAX;
    let mut min_y = u32::MAX;
    let mut max_x = 0u32;
    let mut max_y = 0u32;

    for inst in instances {
        let pos = inst.position();
        let pos_rt = [pos[0] - viewport_offset[0], pos[1] - viewport_offset[1]];
        let cr = inst.clip_rect();
        let clip_rt = if cr == NO_CLIP {
            NO_CLIP
        } else {
            [
                cr[0] - viewport_offset[0],
                cr[1] - viewport_offset[1],
                cr[2],
                cr[3],
            ]
        };
        let rect = physical_glyph_bounds(
            pos_rt,
            inst.size(),
            inst.transform(),
            inst.raw_origin(),
            clip_rt,
            viewport,
            extra_scissor,
        );
        if rect.width == 0 || rect.height == 0 {
            continue;
        }
        min_x = min_x.min(rect.x);
        min_y = min_y.min(rect.y);
        max_x = max_x.max(rect.x.saturating_add(rect.width));
        max_y = max_y.max(rect.y.saturating_add(rect.height));
    }

    if min_x >= max_x || min_y >= max_y {
        DamageRegion::new(0, 0, 0, 0)
    } else {
        DamageRegion::new(min_x, min_y, max_x - min_x, max_y - min_y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::glyph_style_buffer::GlyphStyle;

    fn inst(layer: GlyphLayer, style: u32, pos: [f32; 2], size: [f32; 2]) -> StyledTextInstance {
        StyledTextInstance::new(pos, size, [0.0, 0.0, 10.0, 10.0])
            .on_layer(layer)
            .with_style(style)
    }

    fn style(blur: f32, shadow_color: [f32; 4]) -> GlyphStyle {
        GlyphStyle {
            shadow_color,
            shadow_blur: blur,
            ..GlyphStyle::plain([1.0, 1.0, 1.0, 1.0], [0.0; 4])
        }
    }

    #[test]
    fn single_glyph_and_hard_shadows_stay_on_direct_fast_path() {
        let black_soft = style(4.0, [0.0, 0.0, 0.0, 0.6]);
        let black_hard = style(0.0, [0.0, 0.0, 0.0, 0.6]);
        let styles = [black_soft, black_hard];
        let lookup = |row: u32| styles.get(row as usize).copied();

        let single = [
            inst(GlyphLayer::Shadow, 0, [10.0, 10.0], [20.0, 20.0]),
            inst(GlyphLayer::Fill, 0, [10.0, 10.0], [20.0, 20.0]),
        ];
        assert!(!has_multi_glyph_blurred_shadow_with(&single, 0..2, &lookup));
        assert_eq!(
            partition_styled_segments_with(&single, 0..2, &lookup),
            vec![StyledSegment::Direct(0..2)]
        );

        let hard_multi = [
            inst(GlyphLayer::Shadow, 1, [10.0, 10.0], [20.0, 20.0]),
            inst(GlyphLayer::Shadow, 1, [30.0, 10.0], [20.0, 20.0]),
            inst(GlyphLayer::Fill, 1, [10.0, 10.0], [20.0, 20.0]),
            inst(GlyphLayer::Fill, 1, [30.0, 10.0], [20.0, 20.0]),
        ];
        assert!(!has_multi_glyph_blurred_shadow_with(
            &hard_multi,
            0..4,
            &lookup
        ));
    }

    #[test]
    fn multi_glyph_blurred_shadows_group_by_shared_shadow_color() {
        let shadow_a = [0.0, 0.0, 0.0, 0.6];
        let shadow_b = [0.2, 0.0, 0.0, 0.5];
        // Rows 0 and 1 have different fill colours (rich text spans) but the
        // exact same shadow_color and blur — they must coalesce into one group.
        let mut span_a1 = style(4.0, shadow_a);
        span_a1.fill = [1.0, 0.0, 0.0, 1.0];
        let mut span_a2 = style(4.0, shadow_a);
        span_a2.fill = [0.0, 0.0, 1.0, 1.0];
        let span_b = style(3.0, shadow_b);
        let styles = [span_a1, span_a2, span_b];
        let lookup = |row: u32| styles.get(row as usize).copied();

        let instances = [
            inst(GlyphLayer::Shadow, 0, [10.0, 10.0], [20.0, 20.0]),
            inst(GlyphLayer::Shadow, 1, [25.0, 10.0], [20.0, 20.0]),
            inst(GlyphLayer::Outline, 0, [10.0, 10.0], [20.0, 20.0]),
            inst(GlyphLayer::Fill, 0, [10.0, 10.0], [20.0, 20.0]),
            inst(GlyphLayer::Shadow, 2, [10.0, 50.0], [20.0, 20.0]),
            inst(GlyphLayer::Shadow, 2, [25.0, 50.0], [20.0, 20.0]),
            inst(GlyphLayer::Fill, 2, [10.0, 50.0], [20.0, 20.0]),
        ];

        assert!(has_multi_glyph_blurred_shadow_with(
            &instances,
            0..7,
            &lookup
        ));
        assert_eq!(
            partition_styled_segments_with(&instances, 0..7, &lookup),
            vec![
                StyledSegment::BlurredShadow {
                    range: 0..2,
                    shadow_color: shadow_a,
                },
                StyledSegment::Direct(2..4),
                StyledSegment::BlurredShadow {
                    range: 4..6,
                    shadow_color: shadow_b,
                },
                StyledSegment::Direct(6..7),
            ]
        );
    }

    #[test]
    fn shadow_run_rt_bounds_applies_viewport_offset_and_clip() {
        let a = inst(GlyphLayer::Shadow, 0, [110.0, 220.0], [20.0, 30.0])
            .with_clip_rect([100.0, 200.0, 45.0, 100.0]);
        let b = inst(GlyphLayer::Shadow, 0, [130.0, 225.0], [25.0, 30.0])
            .with_clip_rect([100.0, 200.0, 45.0, 100.0]);

        let bounds = shadow_run_rt_bounds(&[a, b], [100.0, 200.0], (200, 200), None);
        // x: [10 - 1, min(55 + 1, 45)] = [9, 45] => width 36
        // y: [20 - 1, 55 + 1] = [19, 56] => height 37
        assert_eq!(bounds, DamageRegion::new(9, 19, 36, 37));
    }
}
