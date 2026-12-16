//! Unified glyph-lane render pass encoder.
//!
//! All five glyph pipelines (plain, color, styled, scalable SDF, and vibrant)
//! share one render-pass setup across the main, feedback, clipped, RTT, and
//! direct text render paths so blend-space, SDF range, glyph contrast, scissor
//! clamping, and timestamp wiring never drift apart.

use std::ops::Range;

use crate::api::text_content::VibrantTextConfig;
use crate::backend::BlendSpace;
use crate::backend::pipelines::{TextUniforms, VibrantTextUniforms};
use crate::compositor::compositor::GlyphSource;
use crate::compositor::error::CompositorError;
use crate::compositor::resources::CompositorResources;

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

    match spec.kind {
        GlyphDrawKind::Plain { source } => {
            let pipeline = resources
                .text_pipeline
                .as_ref()
                .ok_or(CompositorError::TextPipelineNotInitialized)?;
            let (atlas_view, raw_buffer, tracked_buffer) = match source {
                PlainGlyphSource::External { atlas_view, buffer } => {
                    (atlas_view, Some(buffer), None)
                }
                PlainGlyphSource::Frame => (
                    resources
                        .text
                        .glyph_atlas
                        .as_ref()
                        .ok_or(CompositorError::TextNotEnabled)?
                        .texture_view(),
                    None,
                    Some(
                        resources
                            .text
                            .text_instance_buffer
                            .as_ref()
                            .ok_or(CompositorError::TextNotEnabled)?,
                    ),
                ),
                PlainGlyphSource::TransformedTree => (
                    resources
                        .text
                        .glyph_atlas
                        .as_ref()
                        .ok_or(CompositorError::TextNotEnabled)?
                        .texture_view(),
                    None,
                    Some(
                        resources
                            .text
                            .rtt_text_instance_buffer
                            .as_ref()
                            .ok_or(CompositorError::TextNotEnabled)?,
                    ),
                ),
                PlainGlyphSource::Extra => (
                    resources
                        .text
                        .glyph_atlas
                        .as_ref()
                        .ok_or(CompositorError::TextNotEnabled)?
                        .texture_view(),
                    None,
                    Some(
                        resources
                            .text
                            .extra_text_instance_buffer
                            .as_ref()
                            .ok_or(CompositorError::TextNotEnabled)?,
                    ),
                ),
            };
            let uniforms = TextUniforms::new(viewport, spec.viewport_offset)
                .with_blend_space(blend_space)
                .with_glyph_contrast(resources.text.glyph_contrast);
            let uniform_bg = pipeline.create_uniform_bind_group(device, &uniforms);
            let atlas_bg = pipeline.atlas_bind_group(device, atlas_view);

            let mut pass = begin_glyph_pass(
                encoder,
                spec.target,
                spec.label,
                spec.load_op,
                viewport,
                spec.explicit_viewport,
                clamped_scissor,
                timestamp_writes,
            );
            pass.set_pipeline(pipeline.pipeline());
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
            let Some(atlas_view) = atlas.texture_view() else {
                return Ok(());
            };
            let buffer = match source {
                GlyphSource::Frame => resources.text.color_text_instance_buffer.as_ref(),
                GlyphSource::TransformedTree => resources.text.rtt_text_instance_buffer.as_ref(),
            }
            .ok_or(CompositorError::TextNotEnabled)?;

            let uniforms =
                TextUniforms::new(viewport, spec.viewport_offset).with_blend_space(blend_space);
            let uniform_bg = pipeline.create_uniform_bind_group(device, &uniforms);
            let atlas_bg = pipeline.atlas_bind_group(device, atlas_view);

            let mut pass = begin_glyph_pass(
                encoder,
                spec.target,
                spec.label,
                spec.load_op,
                viewport,
                spec.explicit_viewport,
                clamped_scissor,
                timestamp_writes,
            );
            pass.set_pipeline(pipeline.pipeline());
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

            let uniforms = TextUniforms::new(viewport, spec.viewport_offset)
                .with_blend_space(blend_space)
                .with_glyph_contrast(resources.text.glyph_contrast);
            let uniform_bg = pipeline.create_uniform_bind_group(device, &uniforms);
            let atlas_bg = pipeline.atlas_bind_group(device, atlas.texture_view());
            let style_bg = pipeline.create_style_bind_group(device, glyph_styles.gpu_buffer());

            let mut pass = begin_glyph_pass(
                encoder,
                spec.target,
                spec.label,
                spec.load_op,
                viewport,
                spec.explicit_viewport,
                clamped_scissor,
                timestamp_writes,
            );
            pass.set_pipeline(pipeline.pipeline());
            pass.set_bind_group(0, &uniform_bg, &[]);
            pass.set_bind_group(1, &atlas_bg, &[]);
            pass.set_bind_group(2, &style_bg, &[]);
            pass.set_vertex_buffer(0, pipeline.vertex_buffer().slice(..));
            buffer.draw(&mut pass, spec.instances);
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

            let uniforms = crate::backend::pipelines::SdfTextUniforms::new(
                viewport,
                [atlas.size() as f32, atlas.size() as f32],
                sdf_generator.range(),
            )
            .with_blend_space(blend_space)
            .with_glyph_contrast(resources.text.glyph_contrast)
            .with_viewport_offset(spec.viewport_offset);
            let uniform_bg = pipeline.create_uniform_bind_group(device, &uniforms);
            let atlas_bg = pipeline.atlas_bind_group(device, atlas.texture_view());
            let style_bg = pipeline.create_style_bind_group(device, glyph_styles.gpu_buffer());

            let mut pass = begin_glyph_pass(
                encoder,
                spec.target,
                spec.label,
                spec.load_op,
                viewport,
                spec.explicit_viewport,
                clamped_scissor,
                timestamp_writes,
            );
            pass.set_pipeline(pipeline.pipeline());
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
            let uniform_bg = pipeline.create_uniform_bind_group(device, &uniforms);
            let atlas_bg = pipeline.atlas_bind_group(device, atlas.texture_view());
            let backdrop_bg = pipeline.backdrop_bind_group(device, backdrop_view);

            let mut pass = begin_glyph_pass(
                encoder,
                spec.target,
                spec.label,
                spec.load_op,
                viewport,
                spec.explicit_viewport,
                clamped_scissor,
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
        depth_stencil_attachment: None,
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
