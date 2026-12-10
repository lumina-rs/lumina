//! Feedback rendering helpers.
//!
//! This module contains helper functions for rendering to feedback target buffers.
//! Feedback effects create trails/motion blur by blending current frame with previous frames.

#![allow(clippy::too_many_arguments)]

#[cfg(feature = "text")]
use crate::api::text_content::VibrantTextConfig;
#[cfg(feature = "text")]
use crate::backend::pipelines::{TextUniforms, VibrantTextUniforms};
use crate::compositor::error::CompositorError;
use crate::compositor::resources::CompositorResources;

#[cfg(feature = "text")]
use super::{InstanceRange, Viewport};

/// Records `draws` into a load-preserving render pass targeting a feedback
/// buffer, wrapping the gpu-profiler timestamp-query lifecycle.
///
/// Every feedback pass shares this attachment shape — `Load`/`Store` color, no
/// depth — so it lives in exactly one place: a change to how feedback trails
/// composite can't reach one pass and silently miss the other three.
fn draw_to_feedback_target(
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    label: &str,
    #[cfg(feature = "gpu-profiler")] gpu_timestamps: Option<
        &crate::compositor::gpu_timestamps::GpuTimestamps,
    >,
    #[cfg(feature = "gpu-profiler")] profiler_label: &str,
    draws: impl FnOnce(&mut wgpu::RenderPass<'_>),
) {
    #[cfg(feature = "gpu-profiler")]
    let query = gpu_timestamps.map(|ts| ts.begin_pass_query(profiler_label, encoder));
    #[cfg(feature = "gpu-profiler")]
    let timestamp_writes = query
        .as_ref()
        .and_then(|q| q.render_pass_timestamp_writes());

    let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            },
            depth_slice: None,
        })],
        depth_stencil_attachment: None,
        timestamp_writes: {
            #[cfg(feature = "gpu-profiler")]
            {
                timestamp_writes
            }
            #[cfg(not(feature = "gpu-profiler"))]
            {
                None
            }
        },
        occlusion_query_set: None,
        multiview_mask: None,
    });

    draws(&mut render_pass);

    drop(render_pass);

    #[cfg(feature = "gpu-profiler")]
    if let (Some(ts), Some(query)) = (gpu_timestamps, query) {
        ts.end_query(encoder, query);
    }
}

/// Renders a batch of quads to feedback target buffer.
pub(super) fn render_quad_batch_to_feedback_target(
    resources: &CompositorResources,
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    start: u32,
    count: u32,
    frame_bind_group: &wgpu::BindGroup,
    texture: Option<&wgpu::BindGroup>,
    textures: Option<&crate::backend::textures::TextureManager>,
    instances: &[crate::backend::buffers::QuadInstance],
    #[cfg(feature = "gpu-profiler")] gpu_timestamps: Option<
        &crate::compositor::gpu_timestamps::GpuTimestamps,
    >,
) -> Result<(), CompositorError> {
    use crate::compositor::texture_batching;

    draw_to_feedback_target(
        encoder,
        target,
        "Feedback Quad Batch",
        #[cfg(feature = "gpu-profiler")]
        gpu_timestamps,
        #[cfg(feature = "gpu-profiler")]
        "feedback_quad_batch",
        |render_pass| {
            render_pass.set_pipeline(resources.sdf_pipeline.pipeline());
            render_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
            render_pass.set_bind_group(2, frame_bind_group, &[]);
            render_pass.set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));

            texture_batching::draw_textured_instances(
                render_pass,
                &resources.background_buffer,
                instances,
                start,
                count,
                &resources.materials,
                textures,
                texture,
                resources.sdf_pipeline.dummy_texture_bind_group(),
            );
        },
    );

    Ok(())
}

/// Renders plain text instances to feedback target buffer.
#[cfg(feature = "text")]
pub(super) fn render_text_instance_range_to_feedback_target(
    resources: &CompositorResources,
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    range: InstanceRange,
    viewport: Viewport,
    #[cfg(feature = "gpu-profiler")] gpu_timestamps: Option<
        &crate::compositor::gpu_timestamps::GpuTimestamps,
    >,
) -> Result<(), CompositorError> {
    let count = range.count;

    if count == 0 {
        return Ok(());
    }

    let text_pipeline = resources
        .text_pipeline
        .as_ref()
        .ok_or(CompositorError::TextPipelineNotInitialized)?;
    let glyph_atlas = resources
        .glyph_atlas
        .as_ref()
        .ok_or(CompositorError::TextNotEnabled)?;
    let text_instance_buffer = resources
        .text_instance_buffer
        .as_ref()
        .ok_or(CompositorError::TextNotEnabled)?;

    let text_uniforms =
        TextUniforms::new([viewport.width as f32, viewport.height as f32], [0.0, 0.0])
            .with_blend_space(crate::backend::BlendSpace::of_format(
                resources.sdf_pipeline.surface_format(),
            ))
            .with_glyph_contrast(resources.glyph_contrast);
    let text_uniform_bind_group = text_pipeline.create_uniform_bind_group(device, &text_uniforms);

    let atlas_bind_group = text_pipeline.atlas_bind_group(device, glyph_atlas.texture_view());

    draw_to_feedback_target(
        encoder,
        target,
        "Feedback Text Batch",
        #[cfg(feature = "gpu-profiler")]
        gpu_timestamps,
        #[cfg(feature = "gpu-profiler")]
        "feedback_text",
        |render_pass| {
            render_pass.set_pipeline(text_pipeline.pipeline());
            render_pass.set_bind_group(0, &text_uniform_bind_group, &[]);
            render_pass.set_bind_group(1, &atlas_bind_group, &[]);
            render_pass.set_vertex_buffer(0, text_pipeline.vertex_buffer().slice(..));
            text_instance_buffer.draw(render_pass, range.start..range.start + count);
        },
    );

    Ok(())
}

/// Renders RGBA color glyph instances to a feedback target buffer.
#[cfg(feature = "text")]
pub(super) fn render_color_text_instance_range_to_feedback_target(
    resources: &CompositorResources,
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    range: InstanceRange,
    viewport: Viewport,
    #[cfg(feature = "gpu-profiler")] gpu_timestamps: Option<
        &crate::compositor::gpu_timestamps::GpuTimestamps,
    >,
) -> Result<(), CompositorError> {
    let count = range.count;
    if count == 0 {
        return Ok(());
    }

    let color_pipeline = resources
        .color_text_pipeline
        .as_ref()
        .ok_or(CompositorError::TextPipelineNotInitialized)?;
    let color_atlas = resources
        .color_glyph_atlas
        .as_ref()
        .ok_or(CompositorError::TextNotEnabled)?;
    let Some(atlas_view) = color_atlas.texture_view() else {
        return Ok(());
    };
    let color_instance_buffer = resources
        .color_text_instance_buffer
        .as_ref()
        .ok_or(CompositorError::TextNotEnabled)?;

    let text_uniforms =
        TextUniforms::new([viewport.width as f32, viewport.height as f32], [0.0, 0.0])
            .with_blend_space(crate::backend::BlendSpace::of_format(
                resources.sdf_pipeline.surface_format(),
            ));
    let text_uniform_bind_group = color_pipeline.create_uniform_bind_group(device, &text_uniforms);
    let atlas_bind_group = color_pipeline.atlas_bind_group(device, atlas_view);

    draw_to_feedback_target(
        encoder,
        target,
        "Feedback Color Text Batch",
        #[cfg(feature = "gpu-profiler")]
        gpu_timestamps,
        #[cfg(feature = "gpu-profiler")]
        "feedback_color_text",
        |render_pass| {
            render_pass.set_pipeline(color_pipeline.pipeline());
            render_pass.set_bind_group(0, &text_uniform_bind_group, &[]);
            render_pass.set_bind_group(1, &atlas_bind_group, &[]);
            render_pass.set_vertex_buffer(0, color_pipeline.vertex_buffer().slice(..));
            color_instance_buffer.draw(render_pass, range.start..range.start + count);
        },
    );

    Ok(())
}

/// Renders scalable (SDF) text instances to feedback target buffer.
#[cfg(feature = "text-sdf")]
pub(super) fn render_sdf_text_instance_range_to_feedback_target(
    resources: &CompositorResources,
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    range: InstanceRange,
    viewport: Viewport,
    #[cfg(feature = "gpu-profiler")] gpu_timestamps: Option<
        &crate::compositor::gpu_timestamps::GpuTimestamps,
    >,
) -> Result<(), CompositorError> {
    let count = range.count;

    if count == 0 {
        return Ok(());
    }

    let sdf_text_pipeline = resources
        .sdf_text_pipeline
        .as_ref()
        .ok_or(CompositorError::TextPipelineNotInitialized)?;
    let sdf_atlas = resources
        .sdf_atlas
        .as_ref()
        .ok_or(CompositorError::TextNotEnabled)?;
    let sdf_generator = resources
        .sdf_generator
        .as_ref()
        .ok_or(CompositorError::TextNotEnabled)?;
    let sdf_instance_buffer = resources
        .sdf_text_instance_buffer
        .as_ref()
        .ok_or(CompositorError::TextNotEnabled)?;

    let sdf_uniforms = crate::backend::pipelines::SdfTextUniforms::new(
        [viewport.width as f32, viewport.height as f32],
        [sdf_atlas.size() as f32, sdf_atlas.size() as f32],
        sdf_generator.range(),
    )
    .with_blend_space(crate::backend::BlendSpace::of_format(
        resources.sdf_pipeline.surface_format(),
    ))
    .with_glyph_contrast(resources.glyph_contrast);
    let uniform_bind_group = sdf_text_pipeline.create_uniform_bind_group(device, &sdf_uniforms);
    let atlas_bind_group = sdf_text_pipeline.atlas_bind_group(device, sdf_atlas.texture_view());
    let style_bind_group = sdf_text_pipeline.create_style_bind_group(
        device,
        resources
            .glyph_styles
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?
            .gpu_buffer(),
    );

    draw_to_feedback_target(
        encoder,
        target,
        "Feedback SDF Text Batch",
        #[cfg(feature = "gpu-profiler")]
        gpu_timestamps,
        #[cfg(feature = "gpu-profiler")]
        "feedback_sdf_text",
        |render_pass| {
            render_pass.set_pipeline(sdf_text_pipeline.pipeline());
            render_pass.set_bind_group(0, &uniform_bind_group, &[]);
            render_pass.set_bind_group(1, &atlas_bind_group, &[]);
            render_pass.set_bind_group(2, &style_bind_group, &[]);
            render_pass.set_vertex_buffer(0, sdf_text_pipeline.vertex_buffer().slice(..));
            sdf_instance_buffer.draw(render_pass, range.start..range.start + count);
        },
    );

    Ok(())
}

/// Renders styled text instances to feedback target buffer.
#[cfg(feature = "text")]
pub(super) fn render_styled_text_instance_range_to_feedback_target(
    resources: &CompositorResources,
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    range: InstanceRange,
    viewport: Viewport,
    #[cfg(feature = "gpu-profiler")] gpu_timestamps: Option<
        &crate::compositor::gpu_timestamps::GpuTimestamps,
    >,
) -> Result<(), CompositorError> {
    let count = range.count;

    if count == 0 {
        return Ok(());
    }

    let styled_pipeline = resources
        .styled_text_pipeline
        .as_ref()
        .ok_or(CompositorError::TextPipelineNotInitialized)?;
    let glyph_atlas = resources
        .glyph_atlas
        .as_ref()
        .ok_or(CompositorError::TextNotEnabled)?;
    let styled_buffer = resources
        .styled_text_instance_buffer
        .as_ref()
        .ok_or(CompositorError::TextNotEnabled)?;

    let text_uniforms =
        TextUniforms::new([viewport.width as f32, viewport.height as f32], [0.0, 0.0])
            .with_blend_space(crate::backend::BlendSpace::of_format(
                resources.sdf_pipeline.surface_format(),
            ))
            .with_glyph_contrast(resources.glyph_contrast);
    let text_uniform_bind_group = styled_pipeline.create_uniform_bind_group(device, &text_uniforms);

    let atlas_bind_group = styled_pipeline.atlas_bind_group(device, glyph_atlas.texture_view());
    let style_bind_group = styled_pipeline.create_style_bind_group(
        device,
        resources
            .glyph_styles
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?
            .gpu_buffer(),
    );

    draw_to_feedback_target(
        encoder,
        target,
        "Feedback Styled Text Batch",
        #[cfg(feature = "gpu-profiler")]
        gpu_timestamps,
        #[cfg(feature = "gpu-profiler")]
        "feedback_styled_text",
        |render_pass| {
            render_pass.set_pipeline(styled_pipeline.pipeline());
            render_pass.set_bind_group(0, &text_uniform_bind_group, &[]);
            render_pass.set_bind_group(1, &atlas_bind_group, &[]);
            render_pass.set_bind_group(2, &style_bind_group, &[]);
            render_pass.set_vertex_buffer(0, styled_pipeline.vertex_buffer().slice(..));
            styled_buffer.draw(render_pass, range.start..range.start + count);
        },
    );

    Ok(())
}

/// Renders vibrant text instances to feedback target buffer.
///
/// Vibrant text samples the vibrant backdrop, which
/// `Compositor::ready_vibrant_draw` fills from `target` first and whose
/// share it covers is `backdrop_scale`.
#[cfg(feature = "text")]
#[allow(clippy::too_many_arguments)]
pub(super) fn render_vibrant_text_instance_range_to_feedback_target(
    resources: &CompositorResources,
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    range: InstanceRange,
    config: &VibrantTextConfig,
    viewport: Viewport,
    backdrop_scale: [f32; 2],
    #[cfg(feature = "gpu-profiler")] gpu_timestamps: Option<
        &crate::compositor::gpu_timestamps::GpuTimestamps,
    >,
) -> Result<(), CompositorError> {
    let count = range.count;

    if count == 0 {
        return Ok(());
    }

    let vibrant_pipeline = resources
        .vibrant_text_pipeline
        .as_ref()
        .ok_or(CompositorError::VibrantTextPipelineNotInitialized)?;
    let glyph_atlas = resources
        .glyph_atlas
        .as_ref()
        .ok_or(CompositorError::TextNotEnabled)?;
    let vibrant_instance_buffer = resources
        .vibrant_text_instance_buffer
        .as_ref()
        .ok_or(CompositorError::TextNotEnabled)?;
    let backdrop_view = &resources
        .vibrant_backdrop
        .as_ref()
        .ok_or(CompositorError::NotInitialized)?
        .view;

    // Update uniforms
    let uniforms = VibrantTextUniforms {
        viewport_size: [viewport.width as f32, viewport.height as f32],
        backdrop_scale,
        primary_color: config.primary_color,
        secondary_color: config.secondary_color,
        vibrancy_params: [config.lum_min, config.lum_max, config.contrast_boost, 0.0],
        viewport_offset: [0.0, 0.0],
        _padding: [0.0, 0.0],
    };
    let vibrant_uniform_bind_group = vibrant_pipeline.create_uniform_bind_group(device, &uniforms);

    // Create bind groups
    let atlas_bind_group = vibrant_pipeline.atlas_bind_group(device, glyph_atlas.texture_view());

    let backdrop_bind_group = vibrant_pipeline.backdrop_bind_group(device, backdrop_view);

    draw_to_feedback_target(
        encoder,
        target,
        "Feedback Vibrant Text Batch",
        #[cfg(feature = "gpu-profiler")]
        gpu_timestamps,
        #[cfg(feature = "gpu-profiler")]
        "feedback_vibrant_text",
        |render_pass| {
            render_pass.set_pipeline(vibrant_pipeline.pipeline());
            render_pass.set_bind_group(0, &vibrant_uniform_bind_group, &[]);
            render_pass.set_bind_group(1, &atlas_bind_group, &[]);
            render_pass.set_bind_group(2, &backdrop_bind_group, &[]);
            render_pass.set_vertex_buffer(0, vibrant_pipeline.vertex_buffer_slice());
            vibrant_instance_buffer.draw(render_pass, range.start..range.start + count);
        },
    );

    Ok(())
}
